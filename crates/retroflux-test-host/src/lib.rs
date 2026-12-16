//! Headless harness for bounded SDK tests. Use as a dev-dependency of a core.

use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_input::ScriptedInput;
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession, Step};
use retroflux_video::FrameRecorder;

/// Each instance owns one machine, an input queue and its capture history.
pub struct TestHost<E> {
    session: NativeSession<E>,
    pub input: ScriptedInput,
    pub video: FrameRecorder,
    pub audio: AudioRecorder,
    pub av: AvHistory,
}

impl<E: Emulator> TestHost<E> {
    pub fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            session: NativeSession::load(content)?,
            input: ScriptedInput::default(),
            video: FrameRecorder::default(),
            audio: AudioRecorder::default(),
            av: AvHistory::default(),
        })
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
    /// A failed restore ends the session, as it would in a runtime host.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let (session, mut host) = self.parts();
        session.restore_state(&mut host, bytes)
    }

    /// Reset only the machine. Observations and queued input survive a reset.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        self.session.reset()
    }
}
