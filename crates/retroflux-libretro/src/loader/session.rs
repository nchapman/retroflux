use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::ptr;

use retroflux_core::{AudioBuffer, Host, MAX_STATE_BYTES, Rtc, SaveRam, SaveState, Session, Step};
use retroflux_libretro_sys::{
    RETRO_DEVICE_JOYPAD, RETRO_DEVICE_NONE, RETRO_MEMORY_RTC, RETRO_MEMORY_SAVE_RAM,
    RETRO_MEMORY_SYSTEM_RAM, RETRO_MEMORY_VIDEO_RAM,
};
use retroflux_libretro_sys::{retro_game_geometry, retro_system_av_info, retro_system_timing};

use super::callbacks::{self, invoke};
use super::disc;
use super::environment::Environment;
use super::{CoreOption, CoreOptionCategory, LibretroCore};
use crate::CoreError;
use crate::content::Content;

/// Standard libretro memory blocks available for observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryRegion {
    SystemRam = RETRO_MEMORY_SYSTEM_RAM,
    VideoRam = RETRO_MEMORY_VIDEO_RAM,
    SaveRam = RETRO_MEMORY_SAVE_RAM,
    Rtc = RETRO_MEMORY_RTC,
}

enum MemoryTransfer<'a> {
    Size,
    Snapshot(&'a mut Vec<u8>),
    Read(&'a mut [u8]),
    Restore(&'a [u8]),
}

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
    core_version: String,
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
        self.start_with_options(host, content, directories, BTreeMap::new())
    }

    /// Apply preferences as soon as options are registered, even in retro_set_environment.
    /// Unknown keys are ignored and stale values fall back to the declared default.
    pub fn start_with_options(
        self,
        host: &mut Host<'_>,
        content: Option<&Path>,
        directories: Directories,
        options: BTreeMap<String, String>,
    ) -> Result<LibretroSession, CoreError> {
        let mut env = Environment::new(directories, options)?;
        env.path = self.path.clone();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            env.api = self.api;
        }
        env.allow_override = self.realtime;
        env.pacing = self.pacing;
        env.log_level = self.log_level;
        env.report = self.observer.map(|_| Default::default());
        let mut session = LibretroSession {
            core: self,
            env,
            content: None,
            initialized: false,
            loaded: false,
            state: State::Active,
            core_name: String::new(),
            core_version: String::new(),
        };
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        {
            session.env.request_window = session.core.request_window.take();
            #[cfg(feature = "gles")]
            {
                session.env.request_gles = session.core.request_gles.take();
            }
        }
        if let Err(error) = session.initialize(host, content) {
            // Preserve the original failure even if cleanup also fails.
            let _ = session.teardown(Some(host));
            return Err(error);
        }
        Ok(session)
    }
}

impl LibretroSession {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn presents_natively(&self) -> bool {
        self.env.native.is_some()
    }

    /// Install display state on the session owner without stepping the core.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn compose_native(
        &mut self,
        scale: retroflux_video::Scale,
        composition: super::NativeComposition,
        redraw: bool,
    ) -> Result<(), CoreError> {
        let window = self
            .env
            .native
            .as_ref()
            .ok_or_else(|| CoreError::Hardware("no native window".into()))?;
        window.update(scale, composition);
        if redraw && let Some(hw) = &mut self.env.hardware {
            hw.redraw_native()?;
        }
        Ok(())
    }

    /// Read a pinned, published GLES texture on the owning context for a save preview.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    pub fn capture_gles(&self, frame: &retroflux_video::GlesFrame) -> Result<Vec<u8>, CoreError> {
        self.env
            .hardware
            .as_ref()
            .ok_or_else(|| CoreError::Hardware("no GLES device".into()))?
            .capture_gles(frame)
            .map_err(CoreError::Hardware)
    }

    /// Capture the unfiltered, top-down game image, never UI or black bars.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn capture_native(&mut self) -> Result<Option<super::native::Capture>, CoreError> {
        if self.env.native.is_some()
            && self.env.has_video
            && let Some(hw) = &mut self.env.hardware
        {
            return hw.capture_native();
        }
        Ok(None)
    }

    /// Consume counts and host timing for direct presentation since the last sample.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn take_native_presentation(&mut self) -> Option<super::NativePresentation> {
        Some(self.env.native.as_ref()?.take_feedback())
    }

    /// A software core needs no offscreen presentation device.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn uses_hardware(&self) -> bool {
        self.env.hardware.is_some()
    }

    /// Attach the presentation device after window creation, before stepping.
    /// A required transfer fails rather than silently benchmarking readback.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn connect_gpu(
        &mut self,
        context: (wgpu::Device, wgpu::Queue, wgpu::TextureFormat),
        required: bool,
    ) -> Result<(), CoreError> {
        let Some(hardware) = &mut self.env.hardware else {
            return if required {
                Err(CoreError::Hardware(
                    "GPU transfer requires hardware rendering".into(),
                ))
            } else {
                Ok(())
            };
        };
        self.env.require_gpu = required;
        let (device, queue, format) = context;
        let output =
            retroflux_gpu::Output::new(device, queue, format).map_err(CoreError::Hardware)?;
        if let Err(reason) = hardware.connect(output) {
            if required {
                return Err(CoreError::Hardware(reason));
            }
            eprintln!("Hardware video: {reason}; using readback");
        }
        Ok(())
    }

    fn initialize(&mut self, host: &mut Host<'_>, path: Option<&Path>) -> Result<(), CoreError> {
        // The environment setter can make requests immediately. Check for failure
        // and shutdown between exports, not just at the end of initialization.
        macro_rules! register {
            ($setter:ident, $callback:ident) => {{
                let setter = self.core.exports.$setter;
                invoke(&mut self.env, Some(host), false, || {
                    // SAFETY: The typed callback has static code lifetime, and invoke
                    // installs routing before the validated export can call it.
                    unsafe { setter(Some(callbacks::$callback)) }
                })?;
                self.check_shutdown()?;
            }};
        }
        let info = invoke(&mut self.env, Some(host), false, || self.core.system_info())??;
        self.check_shutdown()?;

        self.env.content_overrides = Some(Default::default());
        register!(retro_set_environment, environment);
        let overrides = self
            .env
            .content_overrides
            .take()
            .expect("registration active");
        invoke(&mut self.env, Some(host), false, || {
            // SAFETY: The environment is registered and this is the first init.
            unsafe { (self.core.exports.retro_init)() };
            // Set before invoke reports callback failures so cleanup is balanced.
            self.initialized = true;
        })?;
        self.check_shutdown()?;

        // Some cores allocate callback storage in retro_init. Libretro only
        // requires AV and input callbacks before the first retro_run.
        register!(retro_set_video_refresh, video);
        register!(retro_set_audio_sample, audio);
        register!(retro_set_audio_sample_batch, audio_batch);
        register!(retro_set_input_poll, poll);
        register!(retro_set_input_state, input);

        self.content = match path {
            Some(path) => Some(Content::prepare(path, &info, &overrides)?),
            None if self.env.no_game => None,
            None => return Err(CoreError::ContentRequired),
        };
        self.core_name = info.name;
        self.core_version = info.version;
        let game = self.content.as_ref().map(|content| {
            *self.env.game_info_ext = content.extended();
            content.game_info()
        });
        self.env.loading = true;
        let load = invoke(&mut self.env, Some(host), false, || {
            let pointer = game.as_ref().map_or(ptr::null(), ptr::from_ref);
            // SAFETY: The descriptor lives through this call and the session owns
            // the backing storage through teardown. Null is negotiated above.
            self.loaded = unsafe { (self.core.exports.retro_load_game)(pointer) };
        });
        self.env.loading = false;
        load?;
        self.check_shutdown()?;
        if !self.loaded {
            return Err(CoreError::LoadRejected);
        }
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        {
            // No more SET_HW_RENDER requests after loading. Release any
            // unused startup sender, including on a software fallback.
            self.env.request_window = None;
            #[cfg(feature = "gles")]
            {
                self.env.request_gles = None;
            }
            if self.env.hardware.is_none() {
                self.env.native = None;
            }
        }
        self.configure(host)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(hardware) = &mut self.env.hardware {
            let geometry = self.env.av.expect("configured AV").geometry;
            let reset = hardware.prepare(
                geometry.max_width,
                geometry.max_height,
                self.env.negotiation,
            )?;
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let super::hardware::Hardware::Vulkan { backend, .. } = hardware
                && !backend.presents_natively()
            {
                self.env.native = None;
            }
            invoke(&mut self.env, Some(host), false, || {
                // SAFETY: The loaded core supplied this callback, and invoke
                // binds its context with a complete framebuffer.
                unsafe { reset() }
            })?;
            self.check_shutdown()?;
        }
        Ok(())
    }

    // Outside step(), signal a clean stop with CoreError::Shutdown while
    // keeping final reads available. Check failed state transfers first:
    // a rejected restore may have left the machine partially modified.
    fn check_shutdown(&mut self) -> Result<(), CoreError> {
        if self.env.shutdown {
            self.state = State::Shutdown;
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

    /// Discard elapsed wall time so the next frame-time callback uses its reference.
    pub fn reset_frame_time(&mut self) {
        self.env.last_frame = None;
    }

    /// Report the negotiated device rate in Hz (zero clears the target).
    /// Keep it across mute and manual steps; it is independent of the core's
    /// source rate and whether a particular step writes to a live device.
    pub fn set_target_sample_rate(&mut self, rate_hz: u32) {
        self.env.target_sample_rate = rate_hz;
    }

    /// Discard elapsed time on pause, even if no manual steps follow.
    pub fn set_pacing(&mut self, pacing: super::Pacing) {
        if pacing == super::Pacing::FrameStepping {
            self.reset_frame_time();
        }
        self.env.pacing = pacing;
    }

    /// Report fast-forward without a known speed limit.
    pub fn set_fast_forwarding(&mut self, active: bool) {
        self.set_fast_forward_ratio(active.then_some(0.0));
    }

    /// Report the applied multiplier (below one means unlimited), or None to stop.
    pub fn set_fast_forward_ratio(&mut self, ratio: Option<f32>) {
        self.env.fast_forward_ratio = ratio;
        if ratio.is_some() {
            self.reset_frame_time();
        }
    }

    /// Latest core request, if any. Poll before choosing the next frame's pacing.
    pub fn fast_forward_override(&self) -> Option<super::FastForwardOverride> {
        self.env.fast_forward_override
    }

    /// The core's latest advisory performance level, if declared.
    pub fn performance_level(&self) -> Option<u32> {
        self.env.performance_level
    }

    /// Whether the core explicitly declares achievements support. This does
    /// not indicate that an achievements service is running.
    pub fn supports_achievements(&self) -> Option<bool> {
        self.env.supports_achievements
    }

    /// Current button and axis labels, updated when the core re-registers.
    pub fn input_descriptors(&self) -> &[super::InputDescriptor] {
        self.env.input.descriptors()
    }

    /// Controller choices, including any device subclasses advertised by the core.
    pub fn controllers(&self) -> &[super::ControllerType] {
        self.env.input.controllers()
    }

    /// Whether the core obtained a rumble interface, even if all motors are idle.
    pub fn rumble_available(&self) -> bool {
        self.env.input.rumble.is_some()
    }

    /// Defaults for single-player hosts. Visit every supported standard pad
    /// port in order: some cores discover peripherals only on the last call.
    /// Special-only ports keep the core's defaults.
    pub fn single_player_pads(&self, users: Option<u32>) -> BTreeMap<u32, u32> {
        self.controllers()
            .iter()
            .filter(|choice| {
                choice.id == RETRO_DEVICE_JOYPAD && users.is_none_or(|n| choice.port < n)
            })
            .map(|choice| {
                (
                    choice.port,
                    if choice.port == 0 {
                        RETRO_DEVICE_JOYPAD
                    } else {
                        RETRO_DEVICE_NONE
                    },
                )
            })
            .collect()
    }

    /// Pin a standard digital pad on P1 and disconnect P2. Leave other ports alone.
    pub fn set_single_pad(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        if self.env.input.describes_pad_pair() {
            self.apply_controller(host, 0, RETRO_DEVICE_JOYPAD)?;
            self.apply_controller(host, 1, RETRO_DEVICE_NONE)
        } else {
            self.set_controller(host, 0, RETRO_DEVICE_JOYPAD)?;
            self.set_controller(host, 1, RETRO_DEVICE_NONE)
        }
    }

    /// Select an exact libretro device ID (including subclass bits) on a
    /// zero-based port. Device 0 disconnects any advertised port. Never infer
    /// choices from button labels or fall back to a standard joypad.
    pub fn set_controller(
        &mut self,
        host: &mut Host<'_>,
        port: u32,
        device: u32,
    ) -> Result<(), CoreError> {
        if self.state != State::Active {
            return Err(CoreError::Ended);
        }
        if !self.env.input.advertises_controller(port, device) {
            return Err(CoreError::Controller { port, device });
        }
        self.apply_controller(host, port, device)
    }

    fn apply_controller(
        &mut self,
        host: &mut Host<'_>,
        port: u32,
        device: u32,
    ) -> Result<(), CoreError> {
        if host.input.max_users().is_some_and(|n| port >= n) {
            return Err(CoreError::Controller { port, device });
        }
        self.begin_operation()?;
        invoke(&mut self.env, Some(host), false, || {
            // SAFETY: Active session and port/device validated against core metadata.
            unsafe { (self.core.exports.retro_set_controller_port_device)(port, device) }
        })?;
        self.check_shutdown()?;
        self.state = State::Active;
        Ok(())
    }

    /// Check explicit choices against the definitions registered for this content.
    pub fn validate_options(&self, requested: &BTreeMap<String, String>) -> Result<(), String> {
        for (key, value) in requested {
            let option = self.options().iter().find(|o| o.key == *key);
            if !option.is_some_and(|o| o.values.contains(value)) {
                let reason = match option {
                    None => format!("unknown core option {key:?}"),
                    Some(o) => format!(
                        "invalid value {value:?} for {key:?}; expected one of {:?}",
                        o.values
                    ),
                };
                return Err(reason);
            }
        }
        Ok(())
    }

    /// Mounted zero-based index and image count, or `Ok(None)` if no images
    /// are available. The index is `None` for an open tray or no selection.
    pub fn disc_status(&mut self) -> Result<Option<disc::DiscStatus>, CoreError> {
        self.disc_operation(|session| disc::status(&mut session.env))
    }

    /// Core-provided label for a zero-based image, or `None` for an invalid
    /// index or unavailable, empty, unterminated or non-UTF-8 text.
    pub fn disc_label(&mut self, index: u32) -> Result<Option<String>, CoreError> {
        self.disc_operation(|session| {
            disc::image_text(&mut session.env, index, disc::ImageText::Label)
        })
    }

    /// Core-reported path as metadata only, with the same availability rules
    /// as [`Self::disc_label`]. The path is neither resolved nor opened.
    pub fn disc_path(&mut self, index: u32) -> Result<Option<String>, CoreError> {
        self.disc_operation(|session| {
            disc::image_text(&mut session.env, index, disc::ImageText::Path)
        })
    }

    /// Select a zero-based image between steps and close the tray. Rejections
    /// are recoverable: query status again, or retry to close an open tray.
    pub fn change_disc(&mut self, index: u32) -> Result<(), CoreError> {
        self.disc_operation(|session| {
            // A rejected selection can still have changed the tray. Retire
            // retained images so neither a repeat nor a save uses the old disc.
            session.invalidate_video()?;
            disc::change(&mut session.env, index)
        })
    }

    fn disc_operation<T>(
        &mut self,
        operation: impl FnOnce(&mut Self) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        self.begin_operation()?;
        let result = operation(self);
        // Ordinary tray refusals aren't callback routing failures.
        if matches!(result, Ok(_) | Err(CoreError::Disc(_))) {
            self.state = State::Active;
        } else if matches!(result, Err(CoreError::Shutdown)) {
            self.state = State::Shutdown;
        }
        result
    }

    /// Current options in registration order, including hidden options.
    pub fn options(&self) -> &[CoreOption] {
        self.env.options.entries()
    }

    /// Supplied preferences plus explicit changes by the core or host.
    /// Includes dormant keys for other content, but not implicit defaults.
    pub fn option_preferences(&self) -> &BTreeMap<String, String> {
        self.env.options.preferences()
    }

    /// V2 categories in registration order.
    pub fn option_categories(&self) -> &[CoreOptionCategory] {
        self.env.options.categories()
    }

    /// Change a selection between steps. Invalid requests leave the session usable.
    pub fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        if self.state != State::Active {
            return Err(CoreError::Ended);
        }
        self.env.options.set(key, value)
    }

    /// After [`Self::set_option`], ask the core to refresh visibility without stepping.
    /// Returns the core's change flag, or `false` if it registered no callback.
    pub fn refresh_option_visibility(&mut self, host: &mut Host<'_>) -> Result<bool, CoreError> {
        self.begin_operation()?;
        let changed = super::options::refresh_visibility(&mut self.env, Some(host))?;
        self.check_shutdown()?;
        self.state = State::Active;
        Ok(changed)
    }

    /// The name reported during registration, independent of the library path.
    pub fn core_name(&self) -> &str {
        &self.core_name
    }

    /// The version reported alongside the core name during registration.
    pub fn core_version(&self) -> &str {
        &self.core_version
    }

    /// Selected content bytes for identification. Full-path content must
    /// remain unchanged while loaded. No-content runs have no reader.
    pub fn content_reader(&self) -> std::io::Result<Option<Box<dyn std::io::Read + '_>>> {
        self.content.as_ref().map(Content::reader).transpose()
    }

    // Final reads may follow a clean shutdown, but must never revive the session.
    fn begin_read(&mut self) -> Result<State, CoreError> {
        let state = self.state;
        if state == State::Failed {
            return Err(CoreError::Ended);
        }
        self.state = State::Failed;
        callbacks::check_thread()?;
        Ok(state)
    }

    /// Copy the entire region, or return an empty vector if unavailable.
    /// Regions larger than 16 MiB or reporting a nonzero size without data are errors.
    /// A final snapshot is allowed after a clean shutdown.
    pub fn read_memory(
        &mut self,
        host: &mut Host<'_>,
        region: MemoryRegion,
    ) -> Result<Vec<u8>, CoreError> {
        let mut bytes = Vec::new();
        self.transfer_memory(host, region, MemoryTransfer::Snapshot(&mut bytes))?;
        Ok(bytes)
    }

    /// Reacquire the region for each transfer. Never retain pointers over
    /// another export, including a second memory query.
    fn transfer_memory(
        &mut self,
        host: &mut Host<'_>,
        region: MemoryRegion,
        transfer: MemoryTransfer<'_>,
    ) -> Result<usize, CoreError> {
        if matches!(transfer, MemoryTransfer::Restore(_)) && self.state != State::Active {
            return Err(CoreError::Ended);
        }
        let state = self.begin_read()?;
        let id = region as u32;
        let size = invoke(&mut self.env, Some(host), false, || {
            // SAFETY: The content is loaded, even after a shutdown step.
            unsafe { (self.core.exports.retro_get_memory_size)(id) }
        })?;
        if state == State::Active {
            self.check_shutdown()?;
        }
        if let Some(report) = &mut self.env.report {
            match region {
                MemoryRegion::SaveRam => report.ram = Some(size),
                MemoryRegion::Rtc => report.rtc = Some(size),
                _ => {}
            }
        }
        transfer.check_size(region, size)?;
        if size != 0 {
            let data = invoke(&mut self.env, Some(host), false, || {
                // SAFETY: Query the same region on the owner thread.
                unsafe { (self.core.exports.retro_get_memory_data)(id) }
            })?;
            if state == State::Active {
                self.check_shutdown()?;
            }
            if data.is_null() {
                return Err(transfer.invalid(region, "nonempty region has a null pointer"));
            }
            // SAFETY: The open contract guarantees initialized readable bytes
            // until the next export. Only persistent regions support restoration.
            unsafe { transfer.apply(region, data.cast(), size) };
        }
        self.state = state;
        Ok(size)
    }

    fn state_size(&mut self, host: &mut Host<'_>, state: State) -> Result<usize, CoreError> {
        self.env.quirks.check_persistent()?;
        let size = invoke(&mut self.env, Some(host), false, || {
            // SAFETY: Content remains loaded until teardown, including after shutdown.
            unsafe { (self.core.exports.retro_serialize_size)() }
        })?;
        if state == State::Active {
            self.check_shutdown()?;
        }
        if let Some(report) = &mut self.env.report {
            report.state = Some(size);
        }
        self.env.quirks.check_persistent()?;
        if size == 0 {
            return Err(self.env.quirks.unavailable("serialization is unsupported"));
        }
        check_state_length(size)?;
        Ok(size)
    }

    /// Check persistent serialization support before an interactive save/load.
    /// A zero size or unsupported quirks need not end an otherwise healthy game.
    pub fn supports_states(&mut self, host: &mut Host<'_>) -> Result<bool, CoreError> {
        self.begin_operation()?;
        let supported = match self.state_size(host, State::Active) {
            Ok(_) => true,
            Err(CoreError::SaveState(_)) => false,
            Err(error) => return Err(error),
        };
        self.state = State::Active;
        Ok(supported)
    }

    fn invalidate_video(&mut self) -> Result<(), CoreError> {
        self.env.has_video = false;
        self.drain_video()?;
        // Paused redraws bypass the video callback. Keep the UI drawable,
        // but don't let either compositor reuse the previous timeline.
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Some(hw) = &mut self.env.hardware {
            hw.invalidate_native();
        }
        Ok(())
    }

    // An operation that replaces core state can free images and command
    // buffers without advancing through the remaining frame indices.
    fn drain_video(&self) -> Result<(), CoreError> {
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Some(hw) = &self.env.hardware {
            hw.drain()?;
        }
        Ok(())
    }

    /// Reset without unloading content, then refresh the host's AV configuration.
    pub fn reset(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        self.begin_operation()?;
        self.invalidate_video()?;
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
        let mut result = callbacks::check_thread().and(self.drain_video());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            if let Some(destroy) = self
                .env
                .hardware
                .as_ref()
                .and_then(|hw| hw.destroy_callback())
            {
                result = result.and(invoke(&mut self.env, host.as_deref_mut(), false, || {
                    // SAFETY: Balance reset while the context and core are live.
                    unsafe { destroy() }
                }));
            }
            self.env.hardware = None;
        }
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
        self.env.discs = None;
        if let Some(mut report) = self.env.report.take() {
            report.options = self.options().len();
            report.descriptors = self.input_descriptors().len();
            report.controllers = self.controllers().len();
            if let Some(observer) = self.core.observer {
                observer(&report);
            }
        }
        result
    }

    fn before_frame(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        if let Some(cb) = self.env.buffer_status {
            let fps = self.env.av.expect("loaded AV").timing.fps;
            let (active, occupancy, likely) = audio_status(host.audio.buffer(), fps);
            invoke(&mut self.env, Some(host), false, || {
                // SAFETY: Registered by the loaded core, invoked synchronously before run.
                unsafe { cb(active, occupancy, likely) }
            })?;
        }
        if !self.env.shutdown
            && let Some(time) = self.env.frame_time
            && let Some(cb) = time.callback
        {
            let delta = frame_interval(
                &mut self.env,
                self.core.realtime,
                time.reference,
                std::time::Instant::now,
            );
            invoke(&mut self.env, Some(host), false, || {
                // SAFETY: Current owner-thread callback, one scalar interval in microseconds.
                unsafe { cb(delta) }
            })?;
        }
        Ok(())
    }
}

fn frame_interval(
    env: &mut Environment,
    realtime: bool,
    reference: i64,
    now: impl FnOnce() -> std::time::Instant,
) -> i64 {
    if !realtime || env.pacing == super::Pacing::FrameStepping || env.fast_forward_ratio.is_some() {
        env.last_frame = None;
        return reference;
    }
    let now = now();
    let Some(previous) = env.last_frame.replace(now) else {
        return reference;
    };
    i64::try_from((now - previous).as_micros()).unwrap_or(i64::MAX)
}

fn audio_status(buffer: Option<AudioBuffer>, fps: f64) -> (bool, u32, bool) {
    let Some(s) = buffer else {
        return (false, 0, false);
    };
    let percent = s.queued.saturating_mul(100) / s.capacity.max(1);
    // During priming the device isn't consuming the queue yet. Skipping
    // video to compensate for a predicted underrun would be premature.
    let low = s.running && (s.queued as f64) * fps < f64::from(s.rate_hz);
    (true, percent.min(100) as u32, low)
}

impl Session for LibretroSession {
    type Error = CoreError;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        self.begin_operation()?;
        self.before_frame(host)?;
        if self.env.shutdown {
            self.state = State::Shutdown;
            return Ok(Step::Shutdown);
        }
        callbacks::run(&mut self.env, Some(host), || {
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

impl MemoryTransfer<'_> {
    fn invalid(&self, region: MemoryRegion, reason: &'static str) -> CoreError {
        match self {
            MemoryTransfer::Snapshot(_) => CoreError::Memory(region, reason),
            _ => CoreError::SaveRam(reason),
        }
    }

    fn check_size(&self, region: MemoryRegion, size: usize) -> Result<(), CoreError> {
        if size > 16 * 1024 * 1024 {
            return Err(self.invalid(region, "region exceeds 16 MiB"));
        }
        let expected = match self {
            MemoryTransfer::Read(bytes) => bytes.len(),
            MemoryTransfer::Restore(bytes) => bytes.len(),
            _ => size,
        };
        if expected != size {
            return Err(self.invalid(region, "region size changed or buffer length differs"));
        }
        Ok(())
    }

    /// # Safety
    /// `data` must be readable for `size` initialized bytes, exclusively writable
    /// for restores, and disjoint from any matching-length transfer buffer.
    unsafe fn apply(self, region: MemoryRegion, data: *mut u8, size: usize) {
        match self {
            Self::Size => {}
            Self::Restore(bytes) => {
                assert!(matches!(region, MemoryRegion::SaveRam | MemoryRegion::Rtc));
                // SAFETY: Only restores require exclusive writable core memory.
                unsafe { std::slice::from_raw_parts_mut(data, size) }.copy_from_slice(bytes);
            }
            Self::Snapshot(bytes) => {
                // SAFETY: The caller guarantees a readable region through this copy.
                bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data, size) });
            }
            Self::Read(bytes) => {
                // SAFETY: The caller guarantees a readable region through this copy.
                bytes.copy_from_slice(unsafe { std::slice::from_raw_parts(data, size) });
            }
        }
    }
}

impl SaveRam for LibretroSession {
    fn save_ram_size(&mut self, host: &mut Host<'_>) -> Result<usize, CoreError> {
        self.transfer_memory(host, MemoryRegion::SaveRam, MemoryTransfer::Size)
    }

    fn read_save_ram(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.transfer_memory(host, MemoryRegion::SaveRam, MemoryTransfer::Read(bytes))?;
        Ok(())
    }

    fn restore_save_ram(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.transfer_memory(host, MemoryRegion::SaveRam, MemoryTransfer::Restore(bytes))?;
        Ok(())
    }
}

impl Rtc for LibretroSession {
    fn rtc_size(&mut self, host: &mut Host<'_>) -> Result<usize, CoreError> {
        self.transfer_memory(host, MemoryRegion::Rtc, MemoryTransfer::Size)
    }

    fn read_rtc(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.transfer_memory(host, MemoryRegion::Rtc, MemoryTransfer::Read(bytes))?;
        Ok(())
    }

    fn restore_rtc(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.transfer_memory(host, MemoryRegion::Rtc, MemoryTransfer::Restore(bytes))?;
        Ok(())
    }
}

fn check_state_length(len: usize) -> Result<(), CoreError> {
    if !(1..=MAX_STATE_BYTES).contains(&len) {
        return Err(CoreError::SaveState(
            "payload must be nonempty and at most 64 MiB",
        ));
    }
    Ok(())
}

impl SaveState for LibretroSession {
    fn capture_state(&mut self, host: &mut Host<'_>) -> Result<Vec<u8>, CoreError> {
        let state = self.begin_read()?;
        let size = self.state_size(host, state)?;
        let mut bytes = vec![0; size];
        let saved = invoke(&mut self.env, Some(host), false, || {
            // SAFETY: The initialized output spans exactly the freshly queried size
            // and is exclusively writable for this synchronous call.
            unsafe { (self.core.exports.retro_serialize)(bytes.as_mut_ptr().cast(), size) }
        })?;
        // A shutdown request must not turn a rejected save into a clean
        // exit: report the failed command and preserve the existing slot.
        if !saved {
            return Err(self.env.quirks.unavailable("retro_serialize failed"));
        }
        if state == State::Active {
            self.check_shutdown()?;
        }
        self.env.quirks.check_persistent()?;
        self.state = state;
        Ok(bytes)
    }

    fn restore_state(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.begin_operation()?;
        check_state_length(bytes.len())?;
        // Current capture size establishes support, not the size a core can
        // read from another session. Pass the bounded payload unchanged.
        self.state_size(host, State::Active)?;
        self.invalidate_video()?;
        let restored = invoke(&mut self.env, Some(host), false, || {
            // SAFETY: Input remains readable for the call. Pass its actual length,
            // not the current capture size. The core validates the saved format.
            unsafe { (self.core.exports.retro_unserialize)(bytes.as_ptr().cast(), bytes.len()) }
        })?;
        // A rejected restore can leave partially mutated RAM even when
        // the core also requests shutdown. Never publish that state.
        if !restored {
            return Err(self.env.quirks.unavailable("retro_unserialize failed"));
        }
        self.check_shutdown()?;
        self.env.quirks.check_persistent()?;
        self.configure(host)?;
        self.state = State::Active;
        Ok(())
    }
}

impl Drop for LibretroSession {
    fn drop(&mut self) {
        let _ = self.teardown(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepped_frames_and_first_resume_use_the_reference_interval() {
        use crate::Pacing;
        use std::time::{Duration, Instant};
        let mut env = Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            Default::default(),
        )
        .unwrap();
        let start = Instant::now();
        let mut tick = |mode, ms| {
            env.pacing = mode;
            frame_interval(&mut env, true, 16666, || start + Duration::from_millis(ms))
        };
        assert_eq!(tick(Pacing::Normal, 0), 16666);
        assert_eq!(tick(Pacing::Normal, 15), 15000);
        assert_eq!(tick(Pacing::FrameStepping, 1000), 16666);
        assert_eq!(tick(Pacing::FrameStepping, 1500), 16666);
        assert_eq!(tick(Pacing::Normal, 2000), 16666);
        assert_eq!(tick(Pacing::Normal, 2017), 17000);
    }

    #[test]
    fn buffering_distinguishes_muted_priming_and_less_than_one_frame() {
        let mut queue = AudioBuffer {
            queued: 400,
            capacity: 1600,
            rate_hz: 48000,
            running: false,
        };
        assert_eq!(audio_status(None, 60.), (false, 0, false));
        assert_eq!(audio_status(Some(queue), 60.), (true, 25, false));
        queue.running = true;
        assert_eq!(audio_status(Some(queue), 60.), (true, 25, true));
        queue.queued = 800;
        assert_eq!(audio_status(Some(queue), 60.), (true, 50, false));
        assert_eq!(audio_status(Some(queue), 50.), (true, 50, true));
    }

    #[test]
    fn audio_prediction_uses_device_time_not_rounded_occupancy() {
        let mut queue = AudioBuffer {
            queued: 799,
            capacity: 6000,
            rate_hz: 48000,
            running: true,
        };
        assert_eq!(audio_status(Some(queue), 60.), (true, 13, true));
        queue.queued = 800;
        assert_eq!(audio_status(Some(queue), 60.), (true, 13, false));
        assert_eq!(audio_status(Some(queue), 59.94), (true, 13, true));
        queue.queued = 801;
        assert_eq!(audio_status(Some(queue), 59.94), (true, 13, false));
        queue.queued = 1500;
        assert_eq!(audio_status(Some(queue), 30.), (true, 25, true));
        queue.running = false;
        queue.queued = 0;
        assert_eq!(audio_status(Some(queue), 30.), (true, 0, false));
    }

    #[test]
    fn hostless_teardown_processes_no_audio_frames_without_failing_the_route() {
        let mut env = Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            Default::default(),
        )
        .unwrap();
        let pairs = [[1i16, -1]; 513];
        let counts = invoke(&mut env, None, false, || {
            [0, 1, 513].map(|frames| {
                // SAFETY: The interleaved stereo array covers every requested prefix.
                unsafe { callbacks::audio_batch(pairs.as_ptr().cast(), frames) }
            })
        })
        .unwrap();
        assert_eq!(counts, [0, 0, 0]);
    }

    #[test]
    fn memory_snapshot_copies_read_only_storage() {
        static DATA: [u8; 4] = [0, 1, 128, 255];
        let mut bytes = Vec::new();
        let transfer = MemoryTransfer::Snapshot(&mut bytes);
        // SAFETY: DATA is initialized, immutable, and independent of the destination.
        unsafe { transfer.apply(MemoryRegion::VideoRam, DATA.as_ptr().cast_mut(), DATA.len()) };
        assert_eq!(bytes, DATA);
        assert_ne!(bytes.as_ptr(), DATA.as_ptr());
    }

    #[test]
    fn memory_sizes_are_checked_before_access() {
        let mut bytes = Vec::new();
        let snapshot = MemoryTransfer::Snapshot(&mut bytes);
        let region = MemoryRegion::SystemRam;
        snapshot.check_size(region, 0).unwrap();
        snapshot.check_size(region, 16 * 1024 * 1024).unwrap();
        assert!(matches!(
            snapshot.check_size(region, 16 * 1024 * 1024 + 1),
            Err(CoreError::Memory(MemoryRegion::SystemRam, _))
        ));
        assert!(snapshot.check_size(region, usize::MAX).is_err());
        assert!(matches!(
            MemoryTransfer::Restore(&[1]).check_size(MemoryRegion::Rtc, 0),
            Err(CoreError::SaveRam(_))
        ));
    }

    #[test]
    fn state_length_is_bounded_before_allocation_or_transfer() {
        assert!(check_state_length(0).is_err());
        check_state_length(1).unwrap();
        check_state_length(MAX_STATE_BYTES).unwrap();
        assert!(check_state_length(MAX_STATE_BYTES + 1).is_err());
        assert!(check_state_length(usize::MAX).is_err());
    }
}
