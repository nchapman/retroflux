use std::path::{Path, PathBuf};
use std::ptr;

use retroflux_core::{Host, SaveRam, Session, Step};
use retroflux_libretro_sys::RETRO_MEMORY_SAVE_RAM;
use retroflux_libretro_sys::{retro_game_geometry, retro_system_av_info, retro_system_timing};

use super::LibretroCore;
use super::callbacks::{self, invoke};
use super::environment::Environment;
use crate::CoreError;
use crate::content::Content;

/// Frontend-managed directories. Both are created before callback registration.
#[derive(Debug, Clone)]
pub struct Directories {
    pub system: PathBuf,
    pub save: PathBuf,
}

/// A synchronous owner-thread session. Reuse the same host services for every call.
/// Call [`Self::close`] to observe teardown errors. Drop still releases core state
/// but cannot forward teardown AV or input callbacks to a borrowed host.
pub struct LibretroSession {
    core: LibretroCore,
    env: Environment,
    content: Option<Content>,
    initialized: bool,
    loaded: bool,
    state: State,
    core_name: String,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Active,
    Shutdown,
    Failed,
}

impl LibretroCore {
    /// Install callbacks, initialize, load content and configure the initial AV mode.
    /// No ROM is required if the core negotiated support for running without one.
    pub fn start(
        self,
        host: &mut Host<'_>,
        content: Option<&Path>,
        directories: Directories,
    ) -> Result<LibretroSession, CoreError> {
        let mut session = LibretroSession {
            core: self,
            env: Environment::new(directories)?,
            content: None,
            initialized: false,
            loaded: false,
            state: State::Active,
            core_name: String::new(),
        };
        if let Err(error) = session.initialize(host, content) {
            // Preserve the original failure even if cleanup also fails.
            let _ = session.teardown(Some(host));
            return Err(error);
        }
        Ok(session)
    }
}

impl LibretroSession {
    fn initialize(&mut self, host: &mut Host<'_>, path: Option<&Path>) -> Result<(), CoreError> {
        let exports = &self.core.exports;
        // The environment setter can make requests immediately. Check for failure
        // and shutdown between exports, not just at the end of initialization.
        macro_rules! register {
            ($setter:ident, $callback:ident) => {{
                invoke(&mut self.env, Some(host), false, || {
                    // SAFETY: The typed callback has static code lifetime, and invoke
                    // installs routing before the validated export can call it.
                    unsafe { (exports.$setter)(Some(callbacks::$callback)) }
                })?;
                self.check_shutdown()?;
            }};
        }
        register!(retro_set_environment, environment);
        register!(retro_set_video_refresh, video);
        register!(retro_set_audio_sample, audio);
        register!(retro_set_audio_sample_batch, audio_batch);
        register!(retro_set_input_poll, poll);
        register!(retro_set_input_state, input);

        let info = invoke(&mut self.env, Some(host), false, || self.core.system_info())??;
        self.check_shutdown()?;
        invoke(&mut self.env, Some(host), false, || {
            // SAFETY: All callbacks are installed, and the core has not been initialized.
            unsafe { (exports.retro_init)() };
            // Set before invoke reports callback failures so cleanup is balanced.
            self.initialized = true;
        })?;
        self.check_shutdown()?;
        self.content = match path {
            Some(path) => Some(Content::prepare(path, &info)?),
            None if self.env.no_game => None,
            None => return Err(CoreError::ContentRequired),
        };
        self.core_name = info.name;
        let game = self.content.as_ref().map(Content::game_info);
        invoke(&mut self.env, Some(host), false, || {
            let pointer = game.as_ref().map_or(ptr::null(), ptr::from_ref);
            // SAFETY: The descriptor lives through this call and the session owns
            // the backing storage through teardown. Null is negotiated above.
            self.loaded = unsafe { (exports.retro_load_game)(pointer) };
        })?;
        self.check_shutdown()?;
        if !self.loaded {
            return Err(CoreError::LoadRejected);
        }
        self.configure(host)
    }

    fn check_shutdown(&self) -> Result<(), CoreError> {
        if self.env.shutdown {
            Err(CoreError::Shutdown)
        } else {
            Ok(())
        }
    }

    fn configure(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        // The header explicitly permits leaving fields such as aspect ratio unset.
        let mut av = retro_system_av_info {
            geometry: retro_game_geometry {
                base_width: 0,
                base_height: 0,
                max_width: 0,
                max_height: 0,
                aspect_ratio: 0.0,
            },
            timing: retro_system_timing {
                fps: 0.0,
                sample_rate: 0.0,
            },
        };
        invoke(&mut self.env, Some(host), false, || {
            // SAFETY: Content loaded successfully and av is initialized and writable.
            unsafe { (self.core.exports.retro_get_system_av_info)(&mut av) }
        })?;
        self.check_shutdown()?;
        if !self.env.configure(host.av, av) {
            return Err(CoreError::InvalidAv);
        }
        Ok(())
    }

    fn begin_operation(&mut self) -> Result<(), CoreError> {
        if self.state != State::Active {
            return Err(CoreError::Ended);
        }
        // A failed operation is terminal. Only commit a successful continuation.
        self.state = State::Failed;
        callbacks::check_thread()
    }

    /// The name reported during registration, independent of the library path.
    pub fn core_name(&self) -> &str {
        &self.core_name
    }

    /// Selected content bytes for identification. Full-path content must
    /// remain unchanged while loaded. No-content runs have no reader.
    pub fn content_reader(&self) -> std::io::Result<Option<Box<dyn std::io::Read + '_>>> {
        self.content.as_ref().map(Content::reader).transpose()
    }

    /// Reacquire the region for each transfer. Never retain pointers over
    /// another export, including a second memory query.
    fn with_save_ram<T>(
        &mut self,
        host: &mut Host<'_>,
        expected: Option<usize>,
        transfer: impl FnOnce(&mut [u8]) -> T,
    ) -> Result<T, CoreError> {
        let state = self.state;
        if state == State::Failed {
            return Err(CoreError::Ended);
        }
        self.state = State::Failed;
        callbacks::check_thread()?;
        let exports = &self.core.exports;
        let size = invoke(&mut self.env, Some(host), false, || {
            // SAFETY: The content is loaded, even after a shutdown step.
            unsafe { (exports.retro_get_memory_size)(RETRO_MEMORY_SAVE_RAM) }
        })?;
        if state == State::Active {
            self.check_shutdown()?;
        }
        if size > 16 * 1024 * 1024 {
            return Err(CoreError::SaveRam("region exceeds 16 MiB"));
        }
        if expected.is_some_and(|n| n != size) {
            return Err(CoreError::SaveRam(
                "region size changed or buffer length differs",
            ));
        }
        let result = if size == 0 {
            transfer(&mut [])
        } else {
            let data = invoke(&mut self.env, Some(host), false, || {
                // SAFETY: Query the same region on the owner thread.
                unsafe { (exports.retro_get_memory_data)(RETRO_MEMORY_SAVE_RAM) }
            })?;
            if state == State::Active {
                self.check_shutdown()?;
            }
            if data.is_null() {
                return Err(CoreError::SaveRam("nonempty region has a null pointer"));
            }
            // SAFETY: The open contract guarantees initialized exclusive bytes
            // until the next call. Length is bounded and no slice can escape.
            transfer(unsafe { std::slice::from_raw_parts_mut(data.cast(), size) })
        };
        self.state = state;
        Ok(result)
    }

    /// Reset without unloading content, then refresh the host's AV configuration.
    pub fn reset(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        self.begin_operation()?;
        invoke(&mut self.env, Some(host), false, || {
            // SAFETY: An active session owns an initialized core with content loaded.
            unsafe { (self.core.exports.retro_reset)() }
        })?;
        self.check_shutdown()?;
        self.configure(host)?;
        self.state = State::Active;
        Ok(())
    }

    /// Unload and deinitialize even after a failed step or a shutdown request.
    pub fn close(mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        self.teardown(Some(host))
    }

    fn teardown(&mut self, mut host: Option<&mut Host<'_>>) -> Result<(), CoreError> {
        let mut result = callbacks::check_thread();
        if std::mem::take(&mut self.loaded) {
            result = result.and(invoke(&mut self.env, host.as_deref_mut(), false, || {
                // SAFETY: Exact counterpart of the single successful load, while the
                // content, response storage and callback route are still live.
                unsafe { (self.core.exports.retro_unload_game)() }
            }));
        }
        if std::mem::take(&mut self.initialized) {
            // Result::and evaluates its argument even if unloading failed.
            result = result.and(invoke(&mut self.env, host, false, || {
                // SAFETY: Called exactly once after init and any required unload.
                unsafe { (self.core.exports.retro_deinit)() }
            }));
        }
        result
    }
}

impl Session for LibretroSession {
    type Error = CoreError;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        self.begin_operation()?;
        invoke(&mut self.env, Some(host), true, || {
            // SAFETY: Only successfully loaded, active sessions reach this point.
            unsafe { (self.core.exports.retro_run)() }
        })?;
        if self.env.shutdown {
            self.state = State::Shutdown;
            return Ok(Step::Shutdown);
        }
        self.state = State::Active;
        Ok(Step::Continue)
    }
}

impl SaveRam for LibretroSession {
    fn save_ram_size(&mut self, host: &mut Host<'_>) -> Result<usize, CoreError> {
        self.with_save_ram(host, None, |ram| ram.len())
    }

    fn read_save_ram(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.with_save_ram(host, Some(bytes.len()), |ram| bytes.copy_from_slice(ram))
    }

    fn restore_save_ram(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        if self.state != State::Active {
            return Err(CoreError::Ended);
        }
        self.with_save_ram(host, Some(bytes.len()), |ram| ram.copy_from_slice(bytes))
    }
}

impl Drop for LibretroSession {
    fn drop(&mut self) {
        let _ = self.teardown(None);
    }
}
