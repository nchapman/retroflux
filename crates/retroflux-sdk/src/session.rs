use std::cell::Cell;

use retroflux_core::{AvInfo, Host, MAX_STATE_BYTES, SaveRam, SaveState, Session};

use crate::{Content, CoreError, Emulator, FrameContext, Step};

/// Adapt an emulator to the runtime without a dynamic library or C callbacks.
pub struct NativeSession<E> {
    emulator: E,
    battery: Box<[Cell<u8>]>,
    state: State,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    NeedsConfiguration,
    Running,
    Shutdown,
    Failed,
}

impl<E: Emulator> NativeSession<E> {
    pub fn load(content: Content<'_>) -> Result<Self, CoreError> {
        if matches!(content, Content::None) && !E::INFO.supports_no_content {
            return Err(format!("{} requires content", E::INFO.name).into());
        }
        if E::SAVE_RAM_BYTES > 16 * 1024 * 1024 {
            return Err("battery RAM exceeds 16 MiB".into());
        }
        if E::STATE_BYTES > MAX_STATE_BYTES {
            return Err("machine state exceeds MAX_STATE_BYTES".into());
        }
        crate::options::validate(E::OPTIONS)?;
        let mut session = Self {
            emulator: E::load(content)?,
            battery: vec![Cell::new(0); E::SAVE_RAM_BYTES].into_boxed_slice(),
            state: State::NeedsConfiguration,
        };
        for option in E::OPTIONS {
            session.set_option(option.key, option.default)?;
        }
        Ok(session)
    }

    /// Query the loaded machine without advancing it or configuring a host.
    pub fn av_info(&self) -> AvInfo {
        self.emulator.av_info()
    }

    /// Fixed storage valid until unload. A frontend may retain the cell pointer
    /// and access it between synchronous calls, never concurrently with the core.
    pub fn battery(&self) -> &[Cell<u8>] {
        &self.battery
    }

    pub fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        self.require_active()?;
        let option = E::OPTIONS
            .iter()
            .find(|option| option.key == key)
            .ok_or_else(|| format!("unknown option {key:?}"))?;
        if !option.values.contains(&value) {
            return Err(format!("invalid choice {value:?} for option {key:?}").into());
        }
        self.with_fixed_av(|emulator| emulator.set_option(key, value))
    }

    /// Capture only machine state. Clean shutdown still permits a final capture.
    pub fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.require_readable()?;
        Self::check_state_size(bytes.len())?;
        self.emulator.serialize(bytes)
    }

    /// Restore without host callbacks. A failed restore ends the session.
    pub fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.require_active()?;
        self.with_fixed_av(|emulator| {
            Self::check_state_size(bytes.len())?;
            emulator.unserialize(bytes)
        })
    }

    fn check_state_size(size: usize) -> Result<(), CoreError> {
        if E::STATE_BYTES == 0 {
            return Err("save states are unsupported".into());
        }
        if size != E::STATE_BYTES {
            return Err(format!("expected {} state bytes, got {size}", E::STATE_BYTES).into());
        }
        Ok(())
    }

    fn with_fixed_av(
        &mut self,
        apply: impl FnOnce(&mut E) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let mode = self.av_info();
        // A hook may partially mutate the machine before returning an error.
        let previous = std::mem::replace(&mut self.state, State::Failed);
        apply(&mut self.emulator)?;
        if self.av_info() != mode {
            return Err("core changed the loaded AV mode".into());
        }
        self.state = previous;
        Ok(())
    }

    /// The machine has requested a clean stop but still permits final capture.
    pub fn is_shutdown(&self) -> bool {
        self.state == State::Shutdown
    }

    fn require_active(&self) -> Result<(), CoreError> {
        if matches!(self.state, State::Shutdown | State::Failed) {
            return Err("session has ended".into());
        }
        Ok(())
    }

    fn require_readable(&self) -> Result<(), CoreError> {
        if self.state == State::Failed {
            return Err("session has failed".into());
        }
        Ok(())
    }

    fn configure(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        if !host.av.configure(self.av_info()) {
            self.state = State::Failed;
            return Err("host rejected the emulator AV configuration".into());
        }
        self.state = State::Running;
        Ok(())
    }

    /// Reset the machine, retaining loaded content. A terminated session must be reloaded.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        self.require_active()?;
        self.with_fixed_av(|emulator| {
            emulator.reset();
            Ok(())
        })?;
        self.state = State::NeedsConfiguration;
        Ok(())
    }
}

impl<E: Emulator> Session for NativeSession<E> {
    type Error = CoreError;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        self.require_active()?;
        if self.state == State::NeedsConfiguration {
            self.configure(host)?;
        }

        host.input.poll();
        let result = self.emulator.run_frame(&mut FrameContext {
            battery: &self.battery,
            input: host.input,
            audio: host.audio,
            video: host.video,
        });
        self.state = match result {
            Ok(Step::Continue) => State::Running,
            Ok(Step::Shutdown) => State::Shutdown,
            Err(_) => State::Failed,
        };
        result
    }
}

impl<E: Emulator> SaveRam for NativeSession<E> {
    fn save_ram_size(&mut self, _: &mut Host<'_>) -> Result<usize, CoreError> {
        self.require_readable()?;
        Ok(self.battery().len())
    }

    fn read_save_ram(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.require_readable()?;
        if bytes.len() != self.battery().len() {
            return Err("save RAM size mismatch".into());
        }
        for (byte, cell) in bytes.iter_mut().zip(self.battery()) {
            *byte = cell.get();
        }
        Ok(())
    }

    fn restore_save_ram(&mut self, _: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.require_active()?;
        if bytes.len() != self.battery().len() {
            return Err("save RAM size mismatch".into());
        }
        for (cell, &byte) in self.battery().iter().zip(bytes) {
            cell.set(byte);
        }
        Ok(())
    }
}

impl<E: Emulator> SaveState for NativeSession<E> {
    fn capture_state(&mut self, _: &mut Host<'_>) -> Result<Vec<u8>, CoreError> {
        self.require_readable()?;
        let mut bytes = vec![0; E::STATE_BYTES];
        self.serialize(&mut bytes)?;
        Ok(bytes)
    }

    fn restore_state(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.unserialize(bytes)?;
        self.configure(host)
    }
}
