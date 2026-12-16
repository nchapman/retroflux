use retroflux_core::{AvInfo, Host, Session};

use crate::{Content, CoreError, Emulator, FrameContext, Step};

/// Adapt an emulator to the runtime without a dynamic library or C callbacks.
pub struct NativeSession<E> {
    emulator: E,
    state: State,
}

#[derive(PartialEq)]
enum State {
    NeedsConfiguration,
    Running,
    Ended,
}

impl<E: Emulator> NativeSession<E> {
    pub fn load(content: Content<'_>) -> Result<Self, CoreError> {
        if matches!(content, Content::None) && !E::INFO.supports_no_content {
            return Err(format!("{} requires content", E::INFO.name).into());
        }
        Ok(Self {
            emulator: E::load(content)?,
            state: State::NeedsConfiguration,
        })
    }

    /// Query the loaded machine without advancing it or configuring a host.
    pub fn av_info(&self) -> AvInfo {
        self.emulator.av_info()
    }

    /// Reset the machine, retaining loaded content. A terminated session must be reloaded.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        if self.state == State::Ended {
            return Err("cannot reset an ended session".into());
        }
        self.emulator.reset();
        self.state = State::NeedsConfiguration;
        Ok(())
    }
}

impl<E: Emulator> Session for NativeSession<E> {
    type Error = CoreError;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        match self.state {
            State::Ended => return Err("cannot step an ended session".into()),
            State::NeedsConfiguration if !host.av.configure(self.av_info()) => {
                self.state = State::Ended;
                return Err("host rejected the emulator AV configuration".into());
            }
            _ => {}
        }

        host.input.poll();
        let result = self.emulator.run_frame(&mut FrameContext {
            input: host.input,
            audio: host.audio,
            video: host.video,
        });
        self.state = match result {
            Ok(Step::Continue) => State::Running,
            Ok(Step::Shutdown) | Err(_) => State::Ended,
        };
        result
    }
}
