use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_void};
use std::path::PathBuf;

use retroflux_core::{AvInfo, AvSink, Geometry, Host, PixelFormat};
use retroflux_libretro_sys::*;

use super::disc::DiscControl;
use super::options::Options;
use super::{CompatibilityReport, Directories, diagnostics, input::InputInfo};
use crate::CoreError;
use crate::content::ContentOverrides;
use std::time::Instant;

/// Host pacing outside fast-forward. Pausing takes priority over fast-forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    Unblocked,
    Normal,
    FrameStepping,
}

/// Latest core request, matching `struct retro_fastforwarding_override` in libretro.h.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FastForwardOverride {
    /// While `fast_forward` is set: negative selects the frontend default,
    /// [0, 1) is unlimited, and >= 1 is a multiple of normal speed.
    pub ratio: f32,
    pub fast_forward: bool,
    /// Whether to show an indicator for core-requested fast-forwarding.
    pub notification: bool,
    /// When set, only the core may control fast-forwarding.
    pub inhibit_toggle: bool,
}

impl FastForwardOverride {
    /// Combine a held frontend hotkey with the core's persistent request.
    pub fn active(self, user_requested: bool) -> bool {
        self.fast_forward || (user_requested && !self.inhibit_toggle)
    }
}

/// All storage handed to the core lives through retro_deinit. Moving a CString
/// (including by rehashing the table) does not move its character buffer.
pub(super) struct Environment {
    pub(super) path: Option<CString>,
    pub(super) input: InputInfo,
    pub(super) discs: Option<std::rc::Rc<DiscControl>>,
    pub(super) report: Option<CompatibilityReport>,
    pub(super) frame_time: Option<retro_frame_time_callback>,
    pub(super) last_frame: Option<Instant>,
    pub(super) buffer_status: retro_audio_buffer_status_callback_t,
    system: CString,
    save: CString,
    pub(super) options: Options,
    pub(super) quirks: SerializationQuirks,
    pub(super) allow_override: bool,
    pub(super) log_level: super::CoreLogLevel,
    pub(super) pacing: Pacing,
    pub(super) target_sample_rate: u32,
    pub(super) fast_forward_ratio: Option<f32>,
    pub(super) fast_forward_override: Option<FastForwardOverride>,
    pub(super) no_game: bool,
    pub(super) supports_achievements: Option<bool>,
    pub(super) performance_level: Option<u32>,
    pub(super) content_overrides: Option<ContentOverrides>,
    pub(super) subsystems: Vec<super::Subsystem>,
    pub(super) game_info_ext: Vec<retro_game_info_ext>,
    pub(super) shutdown: bool,
    pub(super) can_dupe: bool,
    pub(super) has_video: bool,
    pub(super) rotation: u32,
    pub(super) format: PixelFormat,
    pub(super) av: Option<retro_system_av_info>,
    pub(super) video_scratch: Vec<u8>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) hardware: Option<super::hardware::Hardware>,
    #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
    pub(super) require_gpu: bool,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) native: Option<super::NativeWindow>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) request_window: Option<super::native::RequestWindow>,
    #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
    pub(super) request_gles: Option<super::RequestGles>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) api: super::HardwareApi,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) reject_software_gpu: bool,
    // The API and window share group are fixed for this environment. A core
    // can repeat its query with a context current, when probing is no longer safe.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    preference: Option<(u32, bool)>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) negotiation: super::vulkan::Negotiation,
    pub(super) loading: bool,
}

fn directory(path: PathBuf) -> Result<CString, CoreError> {
    let absolute = std::fs::create_dir_all(&path)
        .and_then(|()| path.canonicalize())
        .map_err(|source| CoreError::Directory { path, source })?;
    let text = absolute
        .to_str()
        .ok_or(CoreError::InvalidEncoding("directory path"))?;
    CString::new(text).map_err(|_| CoreError::InvalidEncoding("directory path"))
}

impl Environment {
    pub(super) fn new(
        dirs: Directories,
        options: BTreeMap<String, String>,
    ) -> Result<Self, CoreError> {
        Ok(Self {
            path: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            hardware: None,
            #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
            require_gpu: false,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            native: None,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            request_window: None,
            #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
            request_gles: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            api: super::HardwareApi::Auto,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            reject_software_gpu: false,
            #[cfg(all(target_os = "linux", feature = "gles"))]
            preference: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            negotiation: Default::default(),
            loading: false,
            input: InputInfo::default(),
            discs: None,
            report: None,
            frame_time: None,
            last_frame: None,
            buffer_status: None,
            system: directory(dirs.system)?,
            save: directory(dirs.save)?,
            options: Options::new(options),
            quirks: SerializationQuirks::default(),
            allow_override: false,
            log_level: super::CoreLogLevel::Info,
            pacing: Pacing::Unblocked,
            target_sample_rate: 0,
            fast_forward_ratio: None,
            fast_forward_override: None,
            no_game: false,
            supports_achievements: None,
            performance_level: None,
            content_overrides: None,
            // SAFETY: The no-game descriptor contains only null pointers, zero size and false flags.
            game_info_ext: vec![unsafe { std::mem::zeroed() }],
            subsystems: Vec::new(),
            shutdown: false,
            can_dupe: false,
            has_video: false,
            rotation: 0,
            format: PixelFormat::Xrgb1555,
            av: None,
            video_scratch: Vec::new(),
        })
    }

    fn throttle_state(&self) -> retro_throttle_state {
        // RetroArch 69a4f0e runloop.c:3223 uses the current AV timing, not
        // measured throughput or the core's pending fast-forward request.
        let fps = self.av.map_or(0.0, |av| av.timing.fps as f32);
        let (mode, rate) = match (self.pacing, self.fast_forward_ratio) {
            (Pacing::FrameStepping, _) => (RETRO_THROTTLE_FRAME_STEPPING, 0.0),
            (_, Some(ratio)) => {
                // PlaybackClock treats ratios below one as unlimited.
                let rate = if ratio >= 1.0 { fps * ratio } else { 0.0 };
                (RETRO_THROTTLE_FAST_FORWARD, rate)
            }
            (Pacing::Normal, None) => (RETRO_THROTTLE_NONE, fps),
            (Pacing::Unblocked, None) => (RETRO_THROTTLE_UNBLOCKED, 0.0),
        };
        retro_throttle_state { mode, rate }
    }

    pub(super) fn configure(&mut self, sink: &mut dyn AvSink, av: retro_system_av_info) -> bool {
        let g = av.geometry;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self
            .hardware
            .as_ref()
            .is_some_and(|hw| !hw.fits(g.max_width, g.max_height))
        {
            return false;
        }
        let t = av.timing;
        if g.base_width > g.max_width || g.base_height > g.max_height || !g.aspect_ratio.is_finite()
        {
            return false;
        }
        let info = AvInfo {
            geometry: Geometry {
                width: g.base_width,
                height: g.base_height,
                aspect_ratio: (g.aspect_ratio > 0.0).then_some(g.aspect_ratio),
            },
            frames_per_second: t.fps,
            sample_rate_hz: t.sample_rate,
        };
        if !info.is_valid() {
            return false;
        }
        let accepted = sink.configure(info);
        if accepted {
            if let Some(report) = &mut self.report {
                report.av = Some((info, self.format));
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(window) = &self.native {
                window.set_geometry(info.geometry);
            }
            self.av = Some(av);
        }
        accepted
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn request_native_window(&mut self) {
        if let Some(request) = self.request_window.take() {
            self.native = request();
        }
    }

    // Probe before the first reply or immediately after negotiation, whichever
    // comes first. A first query from context_reset already has EGL current.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    fn probe_preference(&mut self, accepted: Option<u32>) {
        use super::{HardwareApi, hardware::gles};

        if self.preference.is_some() {
            return;
        }
        self.preference = match self.api {
            HardwareApi::Auto => {
                let tag = accepted.unwrap_or_else(|| {
                    gles::desktop_preference(
                        self.reject_software_gpu,
                        #[cfg(feature = "gpu")]
                        || {
                            self.request_native_window();
                            self.native.clone()
                        },
                    )
                });
                Some((tag, true))
            }
            #[cfg(feature = "gpu")]
            HardwareApi::Handheld { prefer_vulkan } => Some((
                if prefer_vulkan {
                    RETRO_HW_CONTEXT_VULKAN
                } else {
                    RETRO_HW_CONTEXT_OPENGLES2
                },
                true,
            )),
            HardwareApi::SharedGles(_) | HardwareApi::OffscreenGles => {
                let (tag, flexible) = gles::preference(self.api, self.reject_software_gpu);
                // The accepted worker still proves support even if the driver
                // cannot allocate another context for probing.
                Some(if tag == RETRO_HW_CONTEXT_NONE {
                    (accepted.unwrap_or(tag), false)
                } else {
                    (tag, flexible)
                })
            }
            _ => None,
        };
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn handheld_driver(&mut self, kind: u32) -> Option<super::HardwareApi> {
        use super::HardwareApi;
        match kind {
            RETRO_HW_CONTEXT_VULKAN => {
                self.request_native_window();
                // A refused target must not mark a software fallback as native.
                let window = self.native.take()?;
                window.handheld_surface()?;
                super::vulkan::Vulkan::preflight(&window)
                    .inspect_err(|error| retroflux_core::log!("Native Vulkan unavailable: {error}"))
                    .ok()?;
                self.native = Some(window);
                Some(HardwareApi::Vulkan)
            }
            #[cfg(feature = "gles")]
            RETRO_HW_CONTEXT_OPENGLES2
            | RETRO_HW_CONTEXT_OPENGLES3
            | RETRO_HW_CONTEXT_OPENGLES_VERSION => {
                let output = self.request_gles.as_mut()?()
                    .inspect_err(|error| retroflux_core::log!("GLES driver unavailable: {error}"))
                    .ok()?;
                Some(output.map_or(HardwareApi::OffscreenGles, HardwareApi::SharedGles))
            }
            _ => None,
        }
    }

    /// The caller guarantees the public header's pointer contract for this command.
    pub(super) unsafe fn command(
        &mut self,
        host: Option<&mut Host<'_>>,
        running: bool,
        cmd: u32,
        data: *mut c_void,
    ) -> bool {
        // SAFETY: These commands handle null explicitly (including probes).
        unsafe {
            match cmd {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER if !data.is_null() => {
                    #[cfg(all(target_os = "linux", feature = "gles"))]
                    {
                        self.probe_preference(None);
                        if let Some((preferred, flexible)) = self.preference {
                            data.cast::<u32>().write(preferred);
                            return flexible;
                        }
                    }
                    data.cast::<u32>().write(match self.api {
                        super::HardwareApi::Vulkan => RETRO_HW_CONTEXT_VULKAN,
                        #[cfg(all(target_os = "linux", feature = "gpu"))]
                        super::HardwareApi::HandheldVulkan => RETRO_HW_CONTEXT_VULKAN,
                        #[cfg(all(target_os = "linux", feature = "gles"))]
                        super::HardwareApi::Gles2(_) => RETRO_HW_CONTEXT_OPENGLES2,
                        #[cfg(all(target_os = "linux", feature = "gles"))]
                        super::HardwareApi::Gles(version) => super::hardware::gles::kind(version),
                        _ => RETRO_HW_CONTEXT_OPENGL_CORE,
                    });
                    return self.api == super::HardwareApi::Auto;
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                RETRO_ENVIRONMENT_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT
                    if !data.is_null() =>
                {
                    // The common interface header is two unsigned 32-bit fields.
                    let kind = data.cast::<u32>();
                    let version = if kind.read() == 0 && self.api.allows_vulkan() {
                        2
                    } else {
                        0
                    };
                    kind.add(1).write(version);
                    return true;
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                RETRO_ENVIRONMENT_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE
                    if self.loading && !data.is_null() =>
                {
                    // Either ordering relative to SET_HW_RENDER is valid.
                    // Copy the known prefix now; callbacks live until teardown.
                    if matches!(self.hardware, Some(super::hardware::Hardware::Gl(_))) {
                        return true;
                    }
                    if self.api.allows_vulkan()
                        && let Some(hooks) = super::vulkan::Negotiation::read(data)
                    {
                        self.negotiation = hooks;
                        return true;
                    }
                    return false;
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE if !data.is_null() => {
                    return self.hardware.as_ref().is_some_and(|hw| hw.interface(data));
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                RETRO_ENVIRONMENT_SET_HW_RENDER if self.loading && self.hardware.is_none() => {
                    let api = self.api;
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    let api = {
                        let handheld = match api {
                            super::HardwareApi::HandheldVulkan => true,
                            #[cfg(feature = "gles")]
                            super::HardwareApi::Handheld { .. } => true,
                            _ => false,
                        };
                        if handheld {
                            // Output slots may be uninitialized. Read only the core's inputs.
                            let req = data.cast::<retro_hw_render_callback>();
                            if req.is_null() || (*req).context_reset.is_none() {
                                return false;
                            }
                            let Some(driver) = self.handheld_driver((*req).context_type) else {
                                return false;
                            };
                            driver
                        } else {
                            self.request_native_window();
                            api
                        }
                    };
                    let accepted = super::hardware::negotiate(
                        &mut self.hardware,
                        api,
                        self.reject_software_gpu,
                        data,
                        #[cfg(all(target_os = "linux", feature = "gpu"))]
                        &mut self.native,
                    );
                    if accepted {
                        #[cfg(all(target_os = "linux", feature = "gles"))]
                        self.probe_preference(Some(
                            (*data.cast::<retro_hw_render_callback>()).context_type,
                        ));
                        // Flycast sends null between hardware frames without first
                        // querying GET_CAN_DUPE. Still require a repeat-capable sink.
                        self.can_dupe = host.is_some_and(|h| h.video.supports_repeat());
                    }
                    return accepted;
                }
                RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO => {
                    if self.content_overrides.is_none() {
                        return false;
                    }
                    let Some(table) = super::subsystem::copy(data.cast()) else {
                        return false;
                    };
                    self.subsystems = table;
                    return true;
                }
                RETRO_ENVIRONMENT_SET_CONTENT_INFO_OVERRIDE => {
                    if data.is_null() {
                        return true;
                    }
                    let Some(current) = &mut self.content_overrides else {
                        return false;
                    };
                    // Copy the terminated list during retro_set_environment. Replace
                    // previous registrations only after reading the entire list.
                    let mut overrides = ContentOverrides::default();
                    let entries = data.cast::<retro_system_content_info_override>();
                    for i in 0..4096 {
                        let entry = &*entries.add(i);
                        if entry.extensions.is_null() {
                            *current = overrides;
                            return true;
                        }
                        let Ok(exts) = CStr::from_ptr(entry.extensions).to_str() else {
                            return false;
                        };
                        overrides.register(exts, entry.need_fullpath, entry.persistent_data);
                    }
                    return false;
                }
                RETRO_ENVIRONMENT_GET_GAME_INFO_EXT if !data.is_null() => {
                    let info = if self.loading {
                        self.game_info_ext.as_ptr()
                    } else {
                        std::ptr::null()
                    };
                    data.cast::<*const retro_game_info_ext>().write(info);
                    return self.loading;
                }
                RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE
                | RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                    self.discs = DiscControl::read(cmd, data);
                    return true;
                }
                RETRO_ENVIRONMENT_SHUTDOWN => {
                    self.shutdown = true;
                    return true;
                }
                RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE
                | RETRO_ENVIRONMENT_GET_INPUT_DEVICE_CAPABILITIES
                | RETRO_ENVIRONMENT_GET_INPUT_MAX_USERS
                | RETRO_ENVIRONMENT_GET_INPUT_BITMASKS
                | RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS
                | RETRO_ENVIRONMENT_SET_CONTROLLER_INFO => {
                    return self.input.command(host, cmd, data);
                }
                RETRO_ENVIRONMENT_GET_LOG_INTERFACE
                | RETRO_ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION
                | RETRO_ENVIRONMENT_SET_MESSAGE
                | RETRO_ENVIRONMENT_SET_MESSAGE_EXT => {
                    return diagnostics::command(self.log_level, cmd, data);
                }
                RETRO_ENVIRONMENT_SET_FASTFORWARDING_OVERRIDE if self.allow_override => {
                    if let Some(request) = data.cast::<FastForwardOverride>().as_ref() {
                        if !request.ratio.is_finite() {
                            return false;
                        }
                        self.fast_forward_override = Some(*request);
                    }
                    return true;
                }
                RETRO_ENVIRONMENT_SET_AUDIO_BUFFER_STATUS_CALLBACK => {
                    self.buffer_status = data
                        .cast::<retro_audio_buffer_status_callback>()
                        .as_ref()
                        .and_then(|cb| cb.callback);
                    return true;
                }
                RETRO_ENVIRONMENT_GET_EXECUTION_PHASE => {
                    // Playback of a recording is not a rollback with corrected inputs.
                    if !data.is_null() {
                        data.cast::<retro_execution_phase>()
                            .write(RETRO_EXECUTION_PHASE_RETAINED);
                    }
                    return true;
                }
                RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT => {
                    // States must remain usable across sessions, including for seek.
                    if !data.is_null() {
                        data.cast::<retro_savestate_context>()
                            .write(RETRO_SAVESTATE_CONTEXT_NORMAL);
                    }
                    return true;
                }
                RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE => {
                    // Muted and headless runs still count source output.
                    if !data.is_null() {
                        data.cast::<retro_av_enable_flags>()
                            .write(RETRO_AV_ENABLE_VIDEO | RETRO_AV_ENABLE_AUDIO);
                    }
                    return true;
                }
                _ => {}
            }
        }
        if data.is_null() {
            // SAFETY: Option commands define their own null probes and resets.
            return unsafe { self.options.command(cmd, data) };
        }

        // SAFETY: Each branch uses the non-null pointer only as the named command's
        // specified input or output type. No reference to core storage escapes.
        unsafe {
            match cmd {
                RETRO_ENVIRONMENT_SET_ROTATION => {
                    let turns = data.cast::<u32>().read() % 4;
                    let accepted = host.is_some_and(|h| h.video.set_rotation(turns));
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    let accepted = accepted || self.native.is_some();
                    if !accepted {
                        return false;
                    }
                    self.rotation = turns;
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    if let Some(window) = &self.native {
                        window.set_rotation(turns);
                    }
                }
                RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION => data.cast::<u32>().write(1),
                RETRO_ENVIRONMENT_SET_FRAME_TIME_CALLBACK => {
                    let cb = data.cast::<retro_frame_time_callback>();
                    // reference may be unset when clearing the callback.
                    self.frame_time = (*cb).callback.map(|_| cb.read());
                    self.last_frame = None;
                }
                RETRO_ENVIRONMENT_GET_LIBRETRO_PATH => data
                    .cast::<*const std::ffi::c_char>()
                    .write(self.path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr())),
                // No configured paths for these purposes. Let the core decide
                // its fallback instead of repurposing system or save storage.
                RETRO_ENVIRONMENT_GET_CORE_ASSETS_DIRECTORY
                | RETRO_ENVIRONMENT_GET_PLAYLIST_DIRECTORY
                | RETRO_ENVIRONMENT_GET_FILE_BROWSER_START_DIRECTORY
                | RETRO_ENVIRONMENT_GET_USERNAME => data
                    .cast::<*const std::ffi::c_char>()
                    .write(std::ptr::null()),
                RETRO_ENVIRONMENT_GET_LANGUAGE => {
                    data.cast::<retro_language>().write(RETRO_LANGUAGE_ENGLISH)
                }
                RETRO_ENVIRONMENT_GET_OVERSCAN => data.cast::<bool>().write(false),
                RETRO_ENVIRONMENT_GET_FASTFORWARDING => {
                    data.cast::<bool>().write(self.fast_forward_ratio.is_some())
                }
                RETRO_ENVIRONMENT_GET_THROTTLE_STATE => data
                    .cast::<retro_throttle_state>()
                    .write(self.throttle_state()),
                RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY => data
                    .cast::<*const std::ffi::c_char>()
                    .write(self.system.as_ptr()),
                RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY => data
                    .cast::<*const std::ffi::c_char>()
                    .write(self.save.as_ptr()),
                RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => self.no_game = data.cast::<bool>().read(),
                RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS
                | RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS_2 => {
                    let flags = data.cast::<u64>();
                    flags.write(self.quirks.negotiate(flags.read()));
                }
                RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL => {
                    self.performance_level = Some(data.cast::<u32>().read());
                }
                RETRO_ENVIRONMENT_SET_SUPPORT_ACHIEVEMENTS => {
                    self.supports_achievements = Some(data.cast::<bool>().read());
                }
                RETRO_ENVIRONMENT_GET_PERF_INTERFACE => {
                    data.cast::<retro_perf_callback>()
                        .write(super::perf::INTERFACE);
                }
                RETRO_ENVIRONMENT_GET_TARGET_SAMPLE_RATE => {
                    // Neither the core source rate nor this step's queue activity
                    // determines the configured output target.
                    if self.target_sample_rate == 0 {
                        return false;
                    }
                    data.cast::<u32>().write(self.target_sample_rate);
                }
                RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                    // Disc hooks borrow no host, but still query the same sink.
                    if let Some(host) = host {
                        self.can_dupe = host.video.supports_repeat();
                    }
                    data.cast::<bool>().write(self.can_dupe);
                }
                RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => {
                    self.format = match data.cast::<retro_pixel_format>().read() {
                        RETRO_PIXEL_FORMAT_0RGB1555 => PixelFormat::Xrgb1555,
                        RETRO_PIXEL_FORMAT_RGB565 => PixelFormat::Rgb565,
                        RETRO_PIXEL_FORMAT_XRGB8888 => PixelFormat::Xrgb8888,
                        _ => return false,
                    };
                }
                RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO if running => {
                    return host.is_some_and(|h| {
                        self.configure(h.av, data.cast::<retro_system_av_info>().read())
                    });
                }
                RETRO_ENVIRONMENT_SET_GEOMETRY if running => {
                    let Some(mut av) = self.av else { return false };
                    // The maximum fields are ignored by this command and may be unset.
                    let g = data.cast::<retro_game_geometry>();
                    av.geometry.base_width = (*g).base_width;
                    av.geometry.base_height = (*g).base_height;
                    av.geometry.aspect_ratio = (*g).aspect_ratio;
                    return host.is_some_and(|h| self.configure(h.av, av));
                }
                _ => return self.options.command(cmd, data),
            }
        }
        true
    }
}

#[derive(Default)]
pub(super) struct SerializationQuirks(u64);

impl SerializationQuirks {
    // Incomplete states suffice for ordinary saves. The file layer requires
    // the same platform and endianness even when the core doesn't request it.
    const SUPPORTED: u64 = (RETRO_SERIALIZATION_QUIRK_INCOMPLETE
        | RETRO_SERIALIZATION_QUIRK_MUST_INITIALIZE
        | RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE
        | RETRO_SERIALIZATION_QUIRK_FRONT_VARIABLE_SIZE
        | RETRO_SERIALIZATION_QUIRK_ENDIAN_DEPENDENT
        | RETRO_SERIALIZATION_QUIRK_PLATFORM_DEPENDENT) as u64;

    fn negotiate(&mut self, flags: u64) -> u64 {
        // Keep even unacknowledged restrictions for persistence checks, without
        // preventing ordinary playback. The header specifies one declaration.
        self.0 |= flags;
        (flags & Self::SUPPORTED) | u64::from(RETRO_SERIALIZATION_QUIRK_FRONT_VARIABLE_SIZE)
    }

    pub(super) fn check_persistent(&self) -> Result<(), CoreError> {
        if self.0 & u64::from(RETRO_SERIALIZATION_QUIRK_SINGLE_SESSION) != 0 {
            return Err(CoreError::SaveState(
                "single-session states cannot be persisted",
            ));
        }
        if self.0 & !Self::SUPPORTED != 0 {
            return Err(CoreError::SaveState("unknown serialization quirks"));
        }
        Ok(())
    }

    pub(super) fn unavailable(&self, reason: &'static str) -> CoreError {
        if self.0 & u64::from(RETRO_SERIALIZATION_QUIRK_MUST_INITIALIZE) != 0 {
            CoreError::SaveState("serialization failed; core possibly not ready (MUST_INITIALIZE)")
        } else {
            CoreError::SaveState(reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment() -> Environment {
        Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            BTreeMap::new(),
        )
        .unwrap()
    }

    #[test]
    fn live_rotation_is_independent_of_av_and_uses_the_sink_reply() {
        use retroflux_core::{
            AudioSink, Control, InputSource, StereoSample, VideoFrame, VideoSink,
        };
        #[derive(Default)]
        struct Sink(Option<u32>);
        impl AudioSink for Sink {
            fn write_samples(&mut self, _: &[StereoSample]) -> usize {
                unreachable!()
            }
        }
        impl InputSource for Sink {
            fn poll(&mut self) {
                unreachable!()
            }
            fn state(&self, _: u32, _: Control) -> i16 {
                unreachable!()
            }
        }
        impl AvSink for Sink {
            fn configure(&mut self, info: AvInfo) -> bool {
                assert_eq!(info.geometry.width, 320);
                true
            }
        }
        impl VideoSink for Sink {
            fn submit_frame(&mut self, _: VideoFrame<'_>) {
                unreachable!()
            }
            fn set_rotation(&mut self, turns: u32) -> bool {
                if self.0.is_none() {
                    return false;
                }
                self.0 = Some(turns);
                true
            }
        }
        let mut env = environment();
        let mut video = Sink(Some(0));
        let mut host = Host {
            video: &mut video,
            input: &mut Sink::default(),
            av: &mut Sink::default(),
            audio: &mut Sink::default(),
        };
        let cmd = RETRO_ENVIRONMENT_SET_ROTATION;
        let mut av = retro_system_av_info {
            geometry: retro_game_geometry {
                base_width: 320,
                base_height: 240,
                max_width: 320,
                max_height: 240,
                aspect_ratio: 0.,
            },
            timing: retro_system_timing {
                fps: 60.,
                sample_rate: 48000.,
            },
        };
        // SAFETY: Each command borrows its declared payload or tests null rejection.
        unsafe {
            let mut turns = 5u32;
            assert!(env.command(Some(&mut host), false, cmd, (&raw mut turns).cast()));
            assert!(env.command(
                Some(&mut host),
                true,
                RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO,
                (&raw mut av).cast()
            ));
            assert_eq!(env.rotation, 1);
            turns = 3;
            assert!(env.command(Some(&mut host), true, cmd, (&raw mut turns).cast()));
            assert!(env.command(
                Some(&mut host),
                true,
                RETRO_ENVIRONMENT_SET_GEOMETRY,
                (&raw mut av.geometry).cast()
            ));
            assert!(!env.command(Some(&mut host), true, cmd, std::ptr::null_mut()));
            let mut raw = Sink::default();
            host.video = &mut raw;
            turns = 2;
            assert!(!env.command(Some(&mut host), true, cmd, (&raw mut turns).cast()));
        }
        assert_eq!(env.rotation, 3);
        assert_eq!(video.0, Some(3));
    }

    #[test]
    fn optional_directories_are_supported_but_unset() {
        let mut env = environment();
        for cmd in [
            RETRO_ENVIRONMENT_GET_CORE_ASSETS_DIRECTORY,
            RETRO_ENVIRONMENT_GET_PLAYLIST_DIRECTORY,
            RETRO_ENVIRONMENT_GET_FILE_BROWSER_START_DIRECTORY,
        ] {
            let mut path = c"sentinel".as_ptr();
            // SAFETY: Writable pointer slot, then a missing slot.
            unsafe {
                assert!(env.command(None, false, cmd, (&raw mut path).cast()));
                assert!(path.is_null());
                assert!(!env.command(None, false, cmd, std::ptr::null_mut()));
            }
        }
    }

    #[test]
    fn execution_phase_is_retained_even_when_probed_before_run() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_GET_EXECUTION_PHASE;
        let mut phase = RETRO_EXECUTION_PHASE_UNKNOWN;
        // SAFETY: Null probe, then writable enum storage.
        unsafe {
            assert!(env.command(None, false, cmd, std::ptr::null_mut()));
            assert!(env.command(None, true, cmd, (&raw mut phase).cast()));
        }
        assert_eq!(phase, RETRO_EXECUTION_PHASE_RETAINED);
    }

    #[test]
    fn accepts_core_achievement_declarations_without_a_service() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_SET_SUPPORT_ACHIEVEMENTS;
        // SAFETY: Null is rejected; each valid call reads one bool.
        unsafe {
            assert!(!env.command(None, false, cmd, std::ptr::null_mut()));
            for mut declared in [true, false] {
                assert!(env.command(None, false, cmd, (&raw mut declared).cast()));
                assert_eq!(env.supports_achievements, Some(declared));
            }
        }
    }

    #[test]
    fn performance_hint_can_change_with_content() {
        let mut env = environment();
        assert_eq!(env.performance_level, None);
        for mut level in [2u32, 0] {
            // SAFETY: One readable unsigned value.
            assert!(unsafe {
                env.command(
                    None,
                    false,
                    RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL,
                    (&raw mut level).cast(),
                )
            });
            assert_eq!(env.performance_level, Some(level));
        }
    }

    #[test]
    fn requested_output_survives_headless_and_muted_playback() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE;
        for (pacing, target) in [
            (Pacing::Unblocked, 0),
            (Pacing::Normal, 48000),
            (Pacing::Normal, 0),
        ] {
            env.pacing = pacing;
            env.target_sample_rate = target;
            let mut flags = u32::MAX;
            // SAFETY: Null probe before playback, then writable flags during a run.
            unsafe {
                assert!(env.command(None, false, cmd, std::ptr::null_mut()));
                assert!(env.command(None, true, cmd, (&raw mut flags).cast()));
            }
            assert_eq!(flags, RETRO_AV_ENABLE_VIDEO | RETRO_AV_ENABLE_AUDIO);
        }
    }

    #[test]
    fn sample_rate_follows_the_configured_target_without_a_live_buffer() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_GET_TARGET_SAMPLE_RATE;
        for hz in [0, 44100, 48000, 0] {
            env.target_sample_rate = hz;
            let mut rate = 123u32;
            // SAFETY: The command receives a writable unsigned integer.
            let ok = unsafe { env.command(None, false, cmd, (&raw mut rate).cast()) };
            assert_eq!(ok, hz != 0);
            assert_eq!(rate, if hz == 0 { 123 } else { hz });
        }
    }

    #[test]
    fn performance_interface_supplies_timers_features_and_core_owned_counters() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_GET_PERF_INTERFACE;
        let mut table = std::mem::MaybeUninit::<retro_perf_callback>::uninit();
        // SAFETY: Success initializes the whole table. Counter storage is exclusive
        // for each callback and the identifier is a static C string.
        unsafe {
            assert!(!env.command(None, false, cmd, std::ptr::null_mut()));
            assert!(env.command(None, false, cmd, table.as_mut_ptr().cast()));
            let api = table.assume_init();
            let ticks = api.get_perf_counter.unwrap();
            let micros = api.get_time_usec.unwrap();
            let before = micros();
            let now = ticks() / 1000;
            assert!(before <= now as i64 && now as i64 <= micros());
            let mask = api.get_cpu_features.unwrap()();
            assert_eq!(mask, api.get_cpu_features.unwrap()());
            #[cfg(target_arch = "aarch64")]
            assert_eq!(
                mask & u64::from(RETRO_SIMD_NEON) != 0,
                std::arch::is_aarch64_feature_detected!("neon")
            );
            #[cfg(target_arch = "x86_64")]
            assert_eq!(
                mask & u64::from(RETRO_SIMD_AVX2) != 0,
                std::is_x86_feature_detected!("avx2")
            );
            let mut counter = retro_perf_counter {
                ident: c"frame".as_ptr(),
                start: 0,
                total: 0,
                call_cnt: 0,
                registered: false,
            };
            for n in 1..=2 {
                api.perf_register.unwrap()(&mut counter);
                assert!(counter.registered);
                let previous = counter.total;
                let start = ticks();
                api.perf_start.unwrap()(&mut counter);
                assert_eq!(counter.call_cnt, n);
                assert!(counter.start >= start);
                let end = ticks();
                api.perf_stop.unwrap()(&mut counter);
                assert!(
                    (end - counter.start..=ticks() - counter.start)
                        .contains(&(counter.total - previous))
                );
            }
            api.perf_log.unwrap()();
        }
    }

    #[test]
    fn subsystem_registration_is_owned_atomic_and_limited_to_the_setter() {
        let mut env = environment();
        let mut name = *b"cart\0";
        let memory = retro_subsystem_memory_info {
            extension: c"sav".as_ptr(),
            type_: 0x111,
        };
        let rom = retro_subsystem_rom_info {
            desc: name.as_ptr().cast(),
            valid_extensions: c"gb|gbc".as_ptr(),
            need_fullpath: true,
            block_extract: false,
            required: false,
            memory: &raw const memory,
            num_memory: 1,
        };
        let mut table = [
            retro_subsystem_info {
                desc: c"Link".as_ptr(),
                ident: c"link".as_ptr(),
                roms: &raw const rom,
                num_roms: 1,
                id: 17,
            },
            // SAFETY: The ABI terminator consists of null pointers and zero counts.
            unsafe { std::mem::zeroed() },
        ];
        let register = |env: &mut Environment, table: &mut [retro_subsystem_info]| {
            // SAFETY: The counted arrays and strings remain live during the callback.
            unsafe {
                env.command(
                    None,
                    false,
                    RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO,
                    table.as_mut_ptr().cast(),
                )
            }
        };
        assert!(!register(&mut env, &mut table));
        env.content_overrides = Some(Default::default());
        assert!(register(&mut env, &mut table));
        name.fill(0);
        let bad = retro_subsystem_memory_info {
            extension: c"../sav".as_ptr(),
            ..memory
        };
        let invalid = retro_subsystem_rom_info {
            memory: &bad,
            ..rom
        };
        table[0].roms = &invalid;
        assert!(!register(&mut env, &mut table));
        let missing = retro_subsystem_rom_info {
            memory: std::ptr::null(),
            ..rom
        };
        table[0].roms = &missing;
        assert!(!register(&mut env, &mut table));
        table[0].roms = &rom;
        table[0].ident = c"Bad".as_ptr();
        assert!(!register(&mut env, &mut table));
        table[0].ident = c"other".as_ptr();
        table[0].roms = std::ptr::null();
        assert!(!register(&mut env, &mut table));
        let saved = &env.subsystems[0];
        assert_eq!(saved.ident, "link");
        assert_eq!(saved.roms[0].description, "cart");
        assert_eq!(saved.roms[0].extensions, ["gb", "gbc"]);
        assert_eq!(saved.roms[0].memory[0].extension, "sav");
        assert_eq!(saved.roms[0].memory[0].id, 0x111);
        assert!(register(&mut env, &mut table[1..]));
        assert!(env.subsystems.is_empty());
    }

    #[test]
    fn content_probes_and_no_game_load() {
        let mut env = environment();
        let set = RETRO_ENVIRONMENT_SET_CONTENT_INFO_OVERRIDE;
        let get = RETRO_ENVIRONMENT_GET_GAME_INFO_EXT;
        let mut info = std::ptr::dangling::<retro_game_info_ext>();
        // SAFETY: Null probes or a writable pointer to the returned descriptor.
        unsafe {
            assert!(env.command(None, false, set, std::ptr::null_mut()));
            assert!(!env.command(None, false, get, (&raw mut info).cast()));
            assert!(info.is_null());
            env.loading = true;
            assert!(!env.command(None, false, get, std::ptr::null_mut()));
            assert!(env.command(None, false, get, (&raw mut info).cast()));
            let empty = info.as_ref().unwrap();
            assert!(empty.full_path.is_null() && empty.data.is_null());
            assert_eq!(empty.size, 0);
        }
    }

    #[test]
    fn content_overrides_are_copied_and_first_extension_wins() {
        let mut env = environment();
        let set = RETRO_ENVIRONMENT_SET_CONTENT_INFO_OVERRIDE;
        let mut entries = [
            retro_system_content_info_override {
                extensions: c"bin||TOML".as_ptr(),
                need_fullpath: false,
                persistent_data: true,
            },
            retro_system_content_info_override {
                extensions: c"toml".as_ptr(),
                need_fullpath: true,
                persistent_data: false,
            },
            retro_system_content_info_override {
                extensions: std::ptr::null(),
                need_fullpath: false,
                persistent_data: false,
            },
        ];
        env.content_overrides = Some(Default::default());
        // SAFETY: A terminated array with static strings, then a null probe.
        unsafe {
            assert!(env.command(None, false, set, entries.as_mut_ptr().cast()));
            assert!(env.command(None, false, set, std::ptr::null_mut()));
        }
        let overrides = env.content_overrides.take().unwrap();
        entries[0] = entries[2];
        // SAFETY: The empty registration is terminated, but too late to apply.
        assert!(!unsafe { env.command(None, false, set, entries.as_mut_ptr().cast()) });
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let system = crate::SystemInfo {
            name: "fixture".into(),
            version: "1".into(),
            api_version: 1,
            extensions: vec!["toml".into()],
            need_fullpath: true,
            block_extract: false,
        };
        let content = crate::content::Content::prepare(&path, &system, &overrides).unwrap();
        let game = content.game_info();
        env.game_info_ext[0] = content.extended();
        env.loading = true;
        let mut info = std::ptr::null::<retro_game_info_ext>();
        // SAFETY: Writable output, with descriptor and backing content still alive.
        unsafe {
            assert!(env.command(
                None,
                false,
                RETRO_ENVIRONMENT_GET_GAME_INFO_EXT,
                (&raw mut info).cast()
            ));
            let ext = info.as_ref().unwrap();
            assert!(ext.persistent_data && !ext.data.is_null());
            assert_eq!((ext.data, ext.size), (game.data, game.size));
            assert_eq!(ext.full_path, game.path);
            assert!(
                !ext.file_in_archive && ext.archive_path.is_null() && ext.archive_file.is_null()
            );
            assert_eq!(CStr::from_ptr(ext.name), c"Cargo");
            assert_eq!(CStr::from_ptr(ext.ext), c"toml");
            assert_eq!(
                CStr::from_ptr(ext.dir).to_str().unwrap(),
                path.parent().unwrap().to_str().unwrap()
            );
        }
    }

    fn throttle(env: &mut Environment) -> (u32, f32) {
        let mut state = retro_throttle_state {
            mode: u32::MAX,
            rate: -1.0,
        };
        // SAFETY: GET_THROTTLE_STATE receives writable output storage.
        assert!(unsafe {
            env.command(
                None,
                false,
                RETRO_ENVIRONMENT_GET_THROTTLE_STATE,
                (&raw mut state).cast(),
            )
        });
        (state.mode, state.rate)
    }

    #[test]
    fn throttle_defaults_to_unblocked_and_requires_output_storage() {
        let mut env = environment();
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_UNBLOCKED, 0.0));
        // SAFETY: Null is rejected before writing the output.
        assert!(!unsafe {
            env.command(
                None,
                false,
                RETRO_ENVIRONMENT_GET_THROTTLE_STATE,
                std::ptr::null_mut(),
            )
        });
    }

    #[test]
    fn throttle_uses_current_av_and_pausing_takes_priority_over_applied_speed() {
        struct Sink;
        impl AvSink for Sink {
            fn configure(&mut self, _: AvInfo) -> bool {
                true
            }
        }
        let mut env = environment();
        env.pacing = Pacing::Normal;
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_NONE, 0.0));
        let mut av = retro_system_av_info {
            geometry: retro_game_geometry {
                base_width: 320,
                base_height: 240,
                max_width: 320,
                max_height: 240,
                aspect_ratio: 0.0,
            },
            timing: retro_system_timing {
                fps: 59.94,
                sample_rate: 48000.0,
            },
        };
        assert!(env.configure(&mut Sink, av));
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_NONE, 59.94));
        for ratio in [0.0, 0.5, 1.0, 2.5] {
            env.fast_forward_ratio = Some(ratio);
            let rate = if ratio >= 1.0 { 59.94 * ratio } else { 0.0 };
            assert_eq!(throttle(&mut env), (RETRO_THROTTLE_FAST_FORWARD, rate));
        }
        av.timing.fps = 50.0;
        assert!(env.configure(&mut Sink, av));
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_FAST_FORWARD, 125.0));
        env.pacing = Pacing::FrameStepping;
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_FRAME_STEPPING, 0.0));
        env.fast_forward_ratio = None;
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_FRAME_STEPPING, 0.0));
        env.pacing = Pacing::Normal;
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_NONE, 50.0));
        env.pacing = Pacing::Unblocked;
        assert_eq!(throttle(&mut env), (RETRO_THROTTLE_UNBLOCKED, 0.0));
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    #[test]
    fn handheld_vulkan_only_reports_a_fixed_preference_without_requesting_a_surface() {
        let mut env = environment();
        env.api = super::super::HardwareApi::HandheldVulkan;
        env.request_window = Some(Box::new(|| None));
        let mut tag = RETRO_HW_CONTEXT_NONE;
        // SAFETY: One writable API tag.
        let flexible = unsafe {
            env.command(
                None,
                true,
                RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER,
                (&raw mut tag).cast(),
            )
        };
        assert_eq!(tag, RETRO_HW_CONTEXT_VULKAN);
        assert!(!flexible);
        assert!(env.request_window.is_some());

        env.loading = true;
        unsafe extern "C" fn reset() {}
        // SAFETY: The descriptor contains only integers, bools and optional callbacks.
        let mut req: retro_hw_render_callback = unsafe { std::mem::zeroed() };
        req.context_reset = Some(reset);
        for kind in [RETRO_HW_CONTEXT_OPENGLES2, RETRO_HW_CONTEXT_VULKAN] {
            req.context_type = kind;
            // SAFETY: The in/out descriptor remains valid throughout the call.
            assert!(!unsafe {
                env.command(
                    None,
                    true,
                    RETRO_ENVIRONMENT_SET_HW_RENDER,
                    (&raw mut req).cast(),
                )
            });
            assert_eq!(
                env.request_window.is_some(),
                kind != RETRO_HW_CONTEXT_VULKAN
            );
            assert!(env.native.is_none());
        }
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn window_without_surface() -> crate::NativeWindow {
        struct MissingSurface;
        // SAFETY: Missing required extensions prevent any native calls.
        unsafe impl crate::HandheldSurface for MissingSurface {
            fn extensions(&self) -> Vec<CString> {
                Vec::new()
            }
            fn size(&self) -> (u32, u32) {
                (640, 480)
            }
            unsafe fn create(
                &self,
                _: &ash::Entry,
                _: &ash::Instance,
                _: ash::vk::PhysicalDevice,
            ) -> Result<ash::vk::SurfaceKHR, String> {
                panic!("missing VK_KHR_surface")
            }
        }
        crate::NativeWindow::handheld(std::sync::Arc::new(MissingSurface))
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    #[test]
    fn duplicate_retry_sees_rotation_before_step_end_and_only_a_swap_consumes_it() {
        let mut env = environment();
        let window = window_without_surface();
        env.native = Some(window.clone());
        for (mut turns, swapped) in [(1_u32, true), (2, false)] {
            // SAFETY: SET_ROTATION borrows one live unsigned integer.
            assert!(unsafe {
                env.command(
                    None,
                    true,
                    RETRO_ENVIRONMENT_SET_ROTATION,
                    (&raw mut turns).cast(),
                )
            });
            // A missed Vulkan frame can retry inside the NULL refresh.
            assert_eq!(window.rotation().turns(), turns);
            if swapped {
                window.presented(Instant::now());
            }
            assert_eq!(window.sync_layout(env.rotation), !swapped);
            assert!(!window.sync_layout(env.rotation));
        }
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    #[test]
    fn handheld_rejects_an_unusable_library_target_before_accepting_vulkan() {
        let mut env = environment();
        env.native = Some(window_without_surface());
        assert_eq!(env.handheld_driver(RETRO_HW_CONTEXT_VULKAN), None);
        assert!(env.native.is_none());
        assert!(env.hardware.is_none());
    }

    #[cfg(all(target_os = "linux", feature = "gles", feature = "gpu"))]
    #[test]
    fn handheld_preference_allows_a_different_core_driver_without_opening_one() {
        use super::super::HardwareApi;
        let mut env = environment();
        env.api = HardwareApi::Handheld {
            prefer_vulkan: true,
        };
        let mut tag = RETRO_HW_CONTEXT_NONE;
        // SAFETY: One writable API tag; querying must not allocate a device.
        let flexible = unsafe {
            env.command(
                None,
                true,
                RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER,
                (&raw mut tag).cast(),
            )
        };
        assert_eq!(tag, RETRO_HW_CONTEXT_VULKAN);
        assert!(flexible);
        assert!(env.hardware.is_none());
    }

    #[cfg(all(target_os = "linux", feature = "gles", feature = "gpu"))]
    #[test]
    fn handheld_gles_readback_requires_a_panel_but_not_a_share_group() {
        use super::super::HardwareApi;
        let mut env = environment();
        env.request_gles = Some(Box::new(|| Err("display closed".into())));
        assert_eq!(env.handheld_driver(RETRO_HW_CONTEXT_OPENGLES2), None);
        env.request_gles = Some(Box::new(|| Ok(None)));
        for kind in [
            RETRO_HW_CONTEXT_OPENGLES2,
            RETRO_HW_CONTEXT_OPENGLES3,
            RETRO_HW_CONTEXT_OPENGLES_VERSION,
        ] {
            assert_eq!(env.handheld_driver(kind), Some(HardwareApi::OffscreenGles));
        }
    }

    #[cfg(all(target_os = "linux", feature = "gles"))]
    #[test]
    #[ignore = "requires Mesa capped to desktop 2.1, GLES 2.0 and no Vulkan ICD"]
    fn auto_prefers_available_gles_without_desktop_gl_or_vulkan() {
        let mut env = environment();
        let mut preferred = RETRO_HW_CONTEXT_NONE;
        let cmd = RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER;
        // SAFETY: The preference command takes one writable context tag.
        assert!(unsafe { env.command(None, true, cmd, (&raw mut preferred).cast()) });
        assert_eq!(preferred, RETRO_HW_CONTEXT_OPENGLES2);
        assert!(env.hardware.is_none());

        // A second query with EGL already current cannot open a fresh
        // worker. The negotiated host preference must nevertheless be stable.
        env.loading = true;
        unsafe extern "C" fn reset() {}
        // SAFETY: The descriptor contains only integers, bools and optional callbacks.
        let mut req: retro_hw_render_callback = unsafe { std::mem::zeroed() };
        req.context_type = preferred;
        req.context_reset = Some(reset);
        // SAFETY: The in/out descriptor remains valid throughout the call.
        assert!(unsafe {
            env.command(
                None,
                true,
                RETRO_ENVIRONMENT_SET_HW_RENDER,
                (&raw mut req).cast(),
            )
        });
        let guard = env.hardware.as_ref().unwrap().bind().unwrap();
        preferred = RETRO_HW_CONTEXT_NONE;
        // SAFETY: Same writable context tag as above.
        assert!(unsafe { env.command(None, true, cmd, (&raw mut preferred).cast()) });
        assert_eq!(preferred, RETRO_HW_CONTEXT_OPENGLES2);
        drop(guard);
    }

    #[cfg(all(target_os = "linux", feature = "gles"))]
    #[test]
    #[ignore = "requires Mesa software GL/GLES and a CPU-only Vulkan ICD"]
    fn software_devices_are_opt_in_and_preserve_vulkan_first_order() {
        unsafe extern "C" fn reset() {}
        for kind in [
            RETRO_HW_CONTEXT_VULKAN,
            RETRO_HW_CONTEXT_OPENGL_CORE,
            RETRO_HW_CONTEXT_OPENGLES2,
        ] {
            for reject in [true, false] {
                let mut env = environment();
                env.loading = true;
                env.reject_software_gpu = reject;
                // SAFETY: Only integers, bools and optional function pointers.
                let mut req: retro_hw_render_callback = unsafe { std::mem::zeroed() };
                req.context_type = kind;
                req.context_reset = Some(reset);
                // SAFETY: The initialized descriptor remains writable through the call.
                let accepted = unsafe {
                    env.command(
                        None,
                        true,
                        RETRO_ENVIRONMENT_SET_HW_RENDER,
                        (&raw mut req).cast(),
                    )
                };
                assert_eq!(accepted, !reject, "context {kind}");
                assert_eq!(env.hardware.is_some(), accepted);
                assert_eq!(req.get_proc_address.is_some(), accepted);
            }
        }
        let mut env = environment();
        // With both APIs available under the software override, exercise
        // the same Vulkan-first ordering as a hardware desktop.
        env.probe_preference(None);
        assert_eq!(env.preference, Some((RETRO_HW_CONTEXT_VULKAN, true)));

        let mut env = environment();
        env.reject_software_gpu = true;
        env.probe_preference(None);
        assert_eq!(env.preference, Some((RETRO_HW_CONTEXT_NONE, true)));
    }

    #[test]
    fn fast_forwarding_reports_applied_state_without_changing_overscan() {
        let mut env = environment();
        assert!(env.fast_forward_ratio.is_none());
        for active in [false, true, false] {
            env.fast_forward_ratio = active.then_some(0.0);
            for (cmd, expected) in [
                (RETRO_ENVIRONMENT_GET_FASTFORWARDING, active),
                (RETRO_ENVIRONMENT_GET_OVERSCAN, false),
            ] {
                let mut output = !expected;
                // SAFETY: Both commands take a writable bool.
                assert!(unsafe { env.command(None, true, cmd, (&raw mut output).cast()) });
                assert_eq!(output, expected);
            }
        }
    }

    #[test]
    fn fast_forward_override_is_copied_and_probes_preserve_it() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_SET_FASTFORWARDING_OVERRIDE;
        assert_eq!(env.fast_forward_override, None);
        // SAFETY: a null probe does not dereference any data.
        assert!(!unsafe {
            env.command(
                None,
                false,
                RETRO_ENVIRONMENT_SET_FASTFORWARDING_OVERRIDE,
                std::ptr::null_mut(),
            )
        });
        env.allow_override = true;
        let mut request = FastForwardOverride {
            ratio: 3.5,
            fast_forward: true,
            notification: true,
            inhibit_toggle: true,
        };
        // SAFETY: SET takes a readable override or a null support probe.
        unsafe {
            assert!(env.command(None, false, cmd, (&raw mut request).cast()));
            let saved = request;
            request.ratio = f32::NAN;
            assert!(!env.command(None, true, cmd, (&raw mut request).cast()));
            assert!(env.command(None, true, cmd, std::ptr::null_mut()));
            assert_eq!(env.fast_forward_override, Some(saved));
            assert!(env.fast_forward_ratio.is_none()); // Not applied yet.
            assert_eq!(throttle(&mut env), (RETRO_THROTTLE_UNBLOCKED, 0.0));
            assert!(saved.active(false));

            request.fast_forward = false;
            request.ratio = -1.0;
            assert!(env.command(None, true, cmd, (&raw mut request).cast()));
            assert!(!env.fast_forward_override.unwrap().active(true));
            request.inhibit_toggle = false;
            assert!(env.command(None, true, cmd, (&raw mut request).cast()));
            assert!(env.fast_forward_override.unwrap().active(true));
            assert!(!env.fast_forward_override.unwrap().active(false));
        }
    }

    #[test]
    fn ordinary_savestates_support_a_null_probe_and_report_normal_context() {
        let mut env = environment();
        let cmd = RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT;
        let mut context = RETRO_SAVESTATE_CONTEXT_UNKNOWN;
        // SAFETY: The command accepts a null probe or a writable context enum.
        unsafe {
            assert!(env.command(None, false, cmd, std::ptr::null_mut()));
            assert!(env.command(None, false, cmd, (&raw mut context).cast()));
        }
        assert_eq!(context, RETRO_SAVESTATE_CONTEXT_NORMAL);
    }

    #[test]
    fn both_commands_negotiate_initialization_without_disabling_persistence() {
        for cmd in [
            RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS,
            RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS_2,
        ] {
            let mut env = environment();
            let mut flags = u64::from(RETRO_SERIALIZATION_QUIRK_MUST_INITIALIZE);
            // SAFETY: Both commands take a live, writable uint64_t.
            assert!(unsafe { env.command(None, false, cmd, (&raw mut flags).cast()) });
            assert_ne!(
                flags & u64::from(RETRO_SERIALIZATION_QUIRK_MUST_INITIALIZE),
                0
            );
            env.quirks.check_persistent().unwrap();
            assert!(
                env.quirks
                    .unavailable("unsupported")
                    .to_string()
                    .contains("MUST_INITIALIZE")
            );
        }
    }

    #[test]
    fn variable_size_is_acknowledged_but_only_the_core_can_request_it() {
        let mut quirks = SerializationQuirks::default();
        let front = u64::from(RETRO_SERIALIZATION_QUIRK_FRONT_VARIABLE_SIZE);
        assert_eq!(quirks.negotiate(front), front);
        assert_eq!(
            quirks.0 & u64::from(RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE),
            0
        );
        let flags = u64::from(
            RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE
                | RETRO_SERIALIZATION_QUIRK_INCOMPLETE
                | RETRO_SERIALIZATION_QUIRK_ENDIAN_DEPENDENT
                | RETRO_SERIALIZATION_QUIRK_PLATFORM_DEPENDENT,
        );
        assert_eq!(quirks.negotiate(flags), flags | front);
        assert_ne!(
            quirks.0 & u64::from(RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE),
            0
        );
        quirks.check_persistent().unwrap();
    }

    #[test]
    fn unsupported_restrictions_are_cleared_but_still_block_persistence() {
        for bit in [u64::from(RETRO_SERIALIZATION_QUIRK_SINGLE_SESSION), 1 << 63] {
            let mut quirks = SerializationQuirks::default();
            assert_eq!(quirks.negotiate(bit) & bit, 0);
            assert!(quirks.check_persistent().is_err());
        }
    }
}
