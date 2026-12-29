//! Headless SDK harness. Use as a dev-dependency of a core.
//!
//! [`TestHost::load`] records output for short tests. For long runs use
//! [`TestHost::load_counting`] or stream into your own bounded sinks with
//! [`TestHost::load_streaming`]. These bounds cover capture, not the emulator
//! or the input script you enqueue.
//!
//! ```
//! use retroflux_sdk::{Content, CoreError, Emulator};
//! use retroflux_test_host::TestHost;
//!
//! fn counts<E: Emulator>(content: Content<'_>) -> Result<(u64, u64), CoreError> {
//!     let mut host = TestHost::<E>::load_counting(content)?;
//!     host.run_frames(100_000)?;
//!     Ok((host.video.presentations(), host.audio.samples()))
//! }
//! ```

pub mod bench;
mod capture;
pub mod conformance;
pub mod cost;
pub mod workload;

pub use capture::{AudioCount, LatestAv, VideoCount};
pub use retroflux_core::{AudioSink, PixelFormat, StereoSample, VideoFrame, VideoSink};

use retroflux_audio::AudioRecorder;
use retroflux_core::{AvSink, Host, Rtc, SaveRam, SaveState};
use retroflux_input::ScriptedInput;
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession, Step};
use retroflux_video::FrameRecorder;

/// One machine, its scripted input and the sinks used across frame budgets.
pub struct TestHost<E, V = FrameRecorder, A = AudioRecorder, M = AvHistory> {
    session: NativeSession<E>,
    pub input: ScriptedInput,
    pub video: V,
    pub audio: A,
    pub av: M,
}

impl<E: Emulator> TestHost<E> {
    /// Retain the last frame, all stereo samples and the full AV history.
    pub fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Self::load_with_options(content, &[])
    }

    /// Record a machine constructed with validated startup choices.
    pub fn load_with_options(
        content: Content<'_>,
        choices: &[(&str, &str)],
    ) -> Result<Self, CoreError> {
        Self::load_with_firmware(content, choices, &[])
    }

    /// Record a machine with explicit startup choices and firmware. For custom
    /// sinks, pass [`NativeSession::load_with_firmware`]'s result to [`Self::from_session`].
    pub fn load_with_firmware(
        content: Content<'_>,
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
    ) -> Result<Self, CoreError> {
        Ok(Self::from_session(
            NativeSession::load_with_firmware(content, choices, files)?,
            FrameRecorder::default(),
            AudioRecorder::default(),
            AvHistory::with_rumble(),
        ))
    }

    /// Count presentations and stereo samples without retaining pixels or audio.
    /// Only the latest accepted AV mode is kept.
    pub fn load_counting(
        content: Content<'_>,
    ) -> Result<TestHost<E, VideoCount, AudioCount, LatestAv>, CoreError> {
        Self::load_streaming(content, VideoCount::default(), AudioCount::default())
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
    ///     host.run_frames(10_000)?;
    ///     Ok(host.audio.0.finish())
    /// }
    /// ```
    pub fn load_streaming<V: VideoSink, A: AudioSink>(
        content: Content<'_>,
        video: V,
        audio: A,
    ) -> Result<TestHost<E, V, A, LatestAv>, CoreError> {
        Ok(TestHost::from_session(
            NativeSession::load(content)?,
            video,
            audio,
            LatestAv::default(),
        ))
    }
}

impl<E: Emulator, V: VideoSink, A: AudioSink, M: AvSink> TestHost<E, V, A, M> {
    /// Attach sinks to a freshly loaded session, e.g. to combine
    /// [`NativeSession::load_with_options`] with counters or streaming hashes.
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

    /// Access the same machine for optional capabilities between frame budgets.
    pub fn session(&mut self) -> &mut NativeSession<E> {
        &mut self.session
    }

    fn parts(&mut self) -> (&mut NativeSession<E>, Host<'_>) {
        let host = Host {
            input: &mut self.input,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        };
        (&mut self.session, host)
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
