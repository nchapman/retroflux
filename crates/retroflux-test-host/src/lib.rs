//! Headless SDK harness. Use as a dev-dependency of a core.
//!
//! [`TestHost::load`] records output for short tests. For long runs use
//! [`TestHost::load_counting`] or stream into your own bounded sinks with
//! [`TestHost::load_streaming`]. These bounds cover capture, not the emulator
//! or the input script you enqueue.
//!
//! Each loader accepts [`retroflux_sdk::Content`] or a configured [`Load`].
//! For a freshly loaded [`NativeSession`], attach the same sinks with
//! [`TestHost::recording`], [`TestHost::counting`] or [`TestHost::streaming`].
//!
//! ```
//! use retroflux_sdk::{Content, CoreError, Emulator};
//! use retroflux_test_host::TestHost;
//!
//! fn counts<E: Emulator>(content: Content<'_>) -> Result<(u64, u64), CoreError> {
//!     let mut host = TestHost::<E>::load_counting(content)?;
//!     if host.run_frames(100_000)? == retroflux_sdk::Step::Shutdown {
//!         return Err("shutdown during counting".into());
//!     }
//!     Ok((host.video.presentations(), host.audio.samples()))
//! }
//! ```

pub mod bench;
mod capture;
pub mod conformance;
pub mod profile;
pub mod seek;
pub mod workload;

pub use capture::{AudioCount, LatestAv, VideoCount};
pub use retroflux_core::{AudioSink, PixelFormat, StereoSample, VideoFrame, VideoSink};

pub use retroflux_audio::AudioRecorder;
use retroflux_core::{AvSink, Host, InputSource, Rtc, SaveRam, SaveState};
use retroflux_input::ScriptedInput;
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_sdk::{CoreError, Emulator, Load, NativeSession, Step};
pub use retroflux_video::FrameRecorder;

/// One machine, its scripted input and the sinks used across frame budgets.
pub struct TestHost<E, V = FrameRecorder, A = AudioRecorder, M = AvHistory> {
    session: NativeSession<E>,
    pub input: ScriptedInput,
    pub video: V,
    pub audio: A,
    pub av: M,
}

/// Bounded sinks for long runs. Construct with [`TestHost::load_counting`]
/// or attach an existing session with [`TestHost::counting`].
pub type CountingHost<E> = TestHost<E, VideoCount, AudioCount, LatestAv>;

impl<E: Emulator> TestHost<E> {
    /// Retain the last frame, all stereo samples and the full AV history.
    pub fn load<'a>(load: impl Into<Load<'a>>) -> Result<Self, CoreError> {
        Ok(Self::recording(NativeSession::load(load)?))
    }

    /// Attach the standard recorders, including rumble history, before the first step.
    pub fn recording(session: NativeSession<E>) -> Self {
        Self::from_session(
            session,
            FrameRecorder::default(),
            AudioRecorder::default(),
            AvHistory::with_rumble(),
        )
    }

    /// Count presentations and stereo samples without retaining pixels or audio.
    /// Only the latest accepted AV mode is kept.
    pub fn load_counting<'a>(load: impl Into<Load<'a>>) -> Result<CountingHost<E>, CoreError> {
        Ok(Self::counting(NativeSession::load(load)?))
    }

    /// Attach bounded counters before the first step, without rumble or AV history.
    pub fn counting(session: NativeSession<E>) -> CountingHost<E> {
        Self::streaming(session, VideoCount::default(), AudioCount::default())
    }

    /// Deliver borrowed frames and stereo batches directly to caller-provided sinks.
    /// The host owns the sinks and retains only the latest accepted AV mode.
    /// Keep sink storage bounded (for example, by updating an incremental hash).
    /// Either sink can be a counter if that stream isn't needed.
    ///
    /// Video repeats require explicit sink support. For visible-pixel hashes,
    /// respect byte pitch and skip padding; the final row may have no padding.
    /// Audio must return the full stereo batch length or the SDK reports a short write.
    ///
    /// ```
    /// use retroflux_sdk::{Content, CoreError, Emulator};
    /// use retroflux_test_host::{AudioSink, StereoSample, TestHost, VideoCount};
    /// use std::hash::Hasher;
    ///
    /// struct AudioHash<H>(H);
    /// impl<H: Hasher> AudioSink for AudioHash<H> {
    ///     fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
    ///         for sample in samples {
    ///             self.0.write(&sample.left.to_le_bytes());
    ///             self.0.write(&sample.right.to_le_bytes());
    ///         }
    ///         samples.len()
    ///     }
    /// }
    ///
    /// fn digest<E: Emulator>(content: Content<'_>, hash: impl Hasher) -> Result<u64, CoreError> {
    ///     let mut host = TestHost::<E>::load_streaming(content, VideoCount::default(), AudioHash(hash))?;
    ///     if host.run_frames(10_000)? == retroflux_sdk::Step::Shutdown {
    ///         return Err("shutdown during hashing".into());
    ///     }
    ///     Ok(host.audio.0.finish())
    /// }
    /// ```
    pub fn load_streaming<'a, V: VideoSink, A: AudioSink>(
        load: impl Into<Load<'a>>,
        video: V,
        audio: A,
    ) -> Result<TestHost<E, V, A, LatestAv>, CoreError> {
        Ok(Self::streaming(NativeSession::load(load)?, video, audio))
    }

    /// Attach caller-provided sinks before the first step. As with [`Self::counting`],
    /// keep only the latest AV mode and do not advertise rumble.
    pub fn streaming<V: VideoSink, A: AudioSink>(
        session: NativeSession<E>,
        video: V,
        audio: A,
    ) -> TestHost<E, V, A, LatestAv> {
        TestHost::from_session(session, video, audio, LatestAv::default())
    }
}

impl<E: Emulator, V: VideoSink, A: AudioSink, M: AvSink> TestHost<E, V, A, M> {
    /// Attach custom video, audio and AV sinks to a freshly loaded session.
    /// Pass it before stepping so the AV sink receives initial configuration.
    pub fn from_session(session: NativeSession<E>, video: V, audio: A, av: M) -> Self {
        Self {
            session,
            input: ScriptedInput::default(),
            video,
            audio,
            av,
        }
    }

    /// Inspect the machine between frame budgets.
    pub fn session(&self) -> &NativeSession<E> {
        &self.session
    }

    /// Change machine settings between frame budgets.
    pub fn session_mut(&mut self) -> &mut NativeSession<E> {
        &mut self.session
    }

    /// Borrow the session and its scripted input and sinks together, for example
    /// to call [`NativeSession::step_in`] or [`NativeSession::step_observed`].
    pub fn parts(&mut self) -> (&mut NativeSession<E>, Host<'_>) {
        let host = Host {
            input: &mut self.input,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        };
        (&mut self.session, host)
    }

    /// Borrow the same session and sinks as [`Self::parts`], but poll a replay
    /// frame or other input source without consuming the queued script.
    /// Profilers can prepare this borrow outside the timed step.
    pub fn parts_with_input<'a>(
        &'a mut self,
        input: &'a mut dyn InputSource,
    ) -> (&'a mut NativeSession<E>, Host<'a>) {
        let (session, host) = self.parts();
        (session, Host { input, ..host })
    }

    pub fn run_frames(&mut self, budget: usize) -> Result<Step, CoreError> {
        let (session, mut host) = self.parts();
        run_steps(session, &mut host, budget)
    }

    /// Copy battery RAM for inspection or a fresh load. Empty if unsupported.
    pub fn save_ram(&mut self) -> Result<Vec<u8>, CoreError> {
        let (session, mut host) = self.parts();
        let mut bytes = vec![0; session.save_ram_size(&mut host)?];
        session.read_save_ram(&mut host, &mut bytes)?;
        Ok(bytes)
    }

    pub fn restore_save_ram(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let (session, mut host) = self.parts();
        session.restore_save_ram(&mut host, bytes)
    }

    /// Copy persistent clock bytes, independently of RAM and machine state.
    pub fn rtc(&mut self) -> Result<Vec<u8>, CoreError> {
        let (session, mut host) = self.parts();
        let mut bytes = vec![0; session.rtc_size(&mut host)?];
        session.read_rtc(&mut host, &mut bytes)?;
        Ok(bytes)
    }

    pub fn restore_rtc(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let (session, mut host) = self.parts();
        session.restore_rtc(&mut host, bytes)
    }

    /// Capture machine state, excluding the two persistent regions.
    pub fn capture_state(&mut self) -> Result<Vec<u8>, CoreError> {
        let (session, mut host) = self.parts();
        session.capture_state(&mut host)
    }

    /// Reconfigure AV after restore, retaining observations and queued input.
    /// Invalid lengths and atomic decoder rejections leave the session usable.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let (session, mut host) = self.parts();
        session.restore_state(&mut host, bytes)
    }

    /// Reset only the machine. Observations and queued input survive a reset.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        self.session.reset()
    }
}
