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
    pub(super) fast_forwarding: bool,
    pub(super) fast_forward_override: Option<FastForwardOverride>,
    pub(super) no_game: bool,
    pub(super) content_overrides: Option<ContentOverrides>,
    pub(super) game_info_ext: Box<retro_game_info_ext>,
    pub(super) shutdown: bool,
    pub(super) can_dupe: bool,
    pub(super) has_video: bool,
    pub(super) format: PixelFormat,
    pub(super) av: Option<retro_system_av_info>,
    pub(super) video_scratch: Vec<u8>,
    #[cfg(target_os = "linux")]
    pub(super) hardware: Option<super::hardware::Hardware>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) require_gpu: bool,
    #[cfg(target_os = "linux")]
    pub(super) api: super::HardwareApi,
    #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
            hardware: None,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            require_gpu: false,
            #[cfg(target_os = "linux")]
            api: super::HardwareApi::Auto,
            #[cfg(target_os = "linux")]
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
            fast_forwarding: false,
            fast_forward_override: None,
            no_game: false,
            content_overrides: None,
            // SAFETY: The no-game descriptor contains only null pointers, zero size and false flags.
            game_info_ext: Box::new(unsafe { std::mem::zeroed() }),
            shutdown: false,
            can_dupe: false,
            has_video: false,
            format: PixelFormat::Xrgb1555,
            av: None,
            video_scratch: Vec::new(),
        })
    }

    pub(super) fn configure(&mut self, sink: &mut dyn AvSink, av: retro_system_av_info) -> bool {
        let g = av.geometry;
        #[cfg(target_os = "linux")]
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
            self.av = Some(av);
        }
        accepted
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
                #[cfg(target_os = "linux")]
                RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER if !data.is_null() => {
                    data.cast::<u32>().write(match self.api {
                        super::HardwareApi::Vulkan => RETRO_HW_CONTEXT_VULKAN,
                        #[cfg(feature = "gles")]
                        super::HardwareApi::Gles2(_) => RETRO_HW_CONTEXT_OPENGLES2,
                        _ => RETRO_HW_CONTEXT_OPENGL_CORE,
                    });
                    return self.api == super::HardwareApi::Auto;
                }
                #[cfg(target_os = "linux")]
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
                #[cfg(target_os = "linux")]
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
                #[cfg(target_os = "linux")]
                RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE if !data.is_null() => {
                    return self.hardware.as_ref().is_some_and(|hw| hw.interface(data));
                }
                #[cfg(target_os = "linux")]
                RETRO_ENVIRONMENT_SET_HW_RENDER if self.loading && self.hardware.is_none() => {
                    let accepted = super::hardware::negotiate(&mut self.hardware, self.api, data);
                    if accepted {
                        // Flycast sends null between hardware frames without first
                        // querying GET_CAN_DUPE. Still require a repeat-capable sink.
                        self.can_dupe = host.is_some_and(|h| h.video.supports_repeat());
                    }
                    return accepted;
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
                        std::ptr::from_ref(self.game_info_ext.as_ref())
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
                RETRO_ENVIRONMENT_GET_USERNAME => data
                    .cast::<*const std::ffi::c_char>()
                    .write(std::ptr::null()),
                RETRO_ENVIRONMENT_GET_LANGUAGE => {
                    data.cast::<retro_language>().write(RETRO_LANGUAGE_ENGLISH)
                }
                RETRO_ENVIRONMENT_GET_OVERSCAN => data.cast::<bool>().write(false),
                RETRO_ENVIRONMENT_GET_FASTFORWARDING => {
                    data.cast::<bool>().write(self.fast_forwarding)
                }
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
                RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL => {} // Advisory only.
                RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                    self.can_dupe = host.is_some_and(|h| h.video.supports_repeat());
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

    pub(super) fn variable_size(&self) -> bool {
        self.0 & u64::from(RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE) != 0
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
        *env.game_info_ext = content.extended();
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

    #[test]
    fn fast_forwarding_reports_applied_state_without_changing_overscan() {
        let mut env = environment();
        assert!(!env.fast_forwarding);
        for active in [false, true, false] {
            env.fast_forwarding = active;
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
            assert!(!env.fast_forwarding); // The frontend has not applied it yet.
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
        assert!(!quirks.variable_size());
        let flags = u64::from(
            RETRO_SERIALIZATION_QUIRK_CORE_VARIABLE_SIZE
                | RETRO_SERIALIZATION_QUIRK_INCOMPLETE
                | RETRO_SERIALIZATION_QUIRK_ENDIAN_DEPENDENT
                | RETRO_SERIALIZATION_QUIRK_PLATFORM_DEPENDENT,
        );
        assert_eq!(quirks.negotiate(flags), flags | front);
        assert!(quirks.variable_size());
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
