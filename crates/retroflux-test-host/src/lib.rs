//! Headless harness for bounded SDK tests. Use as a dev-dependency of a core.

use retroflux_audio::AudioRecorder;
use retroflux_core::Host;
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

    pub fn run_frames(&mut self, budget: usize) -> Result<Step, CoreError> {
        let mut host = Host {
            input: &mut self.input,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        };
        run_steps(&mut self.session, &mut host, budget)
    }

    /// Reset only the machine. Observations and queued input survive a reset.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        self.session.reset()
    }
}
