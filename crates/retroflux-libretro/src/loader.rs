use std::collections::{HashMap, hash_map::Entry};
use std::ffi::{CStr, CString, c_char};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, MutexGuard, TryLockError};

use libloading::Library;
use retroflux_libretro_sys::{Exports, RETRO_API_VERSION, retro_system_info};

use crate::{CoreError, SystemInfo};

mod callbacks;
mod diagnostics;
mod disc;
mod environment;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod hardware;
mod input;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod native;
#[cfg(all(target_os = "linux", feature = "gpu"))]
pub use native::{
    HandheldSurface, NativeComposition, NativeOverlay, NativePresentation, NativeWindow,
    WaylandWindow,
};
#[cfg(all(
    any(
        feature = "gl",
        feature = "vulkan",
        all(feature = "gles", target_os = "linux")
    ),
    any(target_os = "linux", target_os = "macos")
))]
pub(crate) mod offscreen;
mod options;
mod perf;
mod report;
mod rumble;
mod session;
mod subsystem;
pub use subsystem::{Subsystem, SubsystemMemory, SubsystemRom};
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod vulkan;

pub use disc::DiscStatus;
pub use environment::{FastForwardOverride, Pacing};
#[cfg(all(target_os = "linux", feature = "gles"))]
pub use hardware::gles::{GlesFences, GlesOutput};
pub use input::{ControllerType, InputDescriptor};
pub use options::{CoreOption, CoreOptionCategory};
pub use report::CompatibilityReport;
pub use session::{Directories, LibretroSession, MemoryRegion};

// A library may register process-lifetime hooks even before retro_init.
// Keep mappings (including rejected plugins) until exit, but don't acquire
// another OS library reference on every game. The guard is the session lease.
#[derive(Default)]
struct Libraries {
    mapped: HashMap<PathBuf, Library>,
    single_use: bool,
}

static LIBRARIES: LazyLock<Mutex<Libraries>> = LazyLock::new(Mutex::default);

/// Linux desktop auto with GLES enabled probes Vulkan, GL Core, then GLES.
/// Other desktop builds advertise GL Core and also accept Vulkan.
/// Explicit selections restrict hardware negotiation, not software rendering.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareApi {
    #[default]
    Auto,
    GlCore,
    Vulkan,
    /// Require this specific minimum declaration, with headless EGL readback.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    Gles(retroflux_core::graphics::GlesVersion),
    /// Permit any compatible GLES tier with pbuffer readback, without sharing textures.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    OffscreenGles,
    /// GLES 2 only, sharing textures with an existing EGL presentation context.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    Gles2(GlesOutput),
    /// Permit any compatible GLES tier with this presentation share group.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    SharedGles(GlesOutput),
    /// Vulkan-only host surface, installed by [LibretroCore::request_handheld_vulkan].
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    HandheldVulkan,
    /// Session-specific driver selection. Install both providers with
    /// [LibretroCore::request_handheld_drivers] before loading content.
    #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
    Handheld {
        prefer_vulkan: bool,
    },
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl HardwareApi {
    fn allows_vulkan(self) -> bool {
        match self {
            Self::Auto | Self::Vulkan => true,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            Self::HandheldVulkan => true,
            #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
            Self::Handheld { .. } => true,
            _ => false,
        }
    }
}

/// Minimum severity for GET_LOG_INTERFACE, independent of frontend messages.
#[derive(Clone, Copy)]
pub enum CoreLogLevel {
    Debug,
    Info,
    Warn,
}

impl Default for CoreLogLevel {
    fn default() -> Self {
        if std::env::var("RETROFLUX_CORE_DEBUG").as_deref() == Ok("1") {
            Self::Debug
        } else {
            Self::Info
        }
    }
}

#[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
type RequestGles = Box<dyn FnMut() -> Result<Option<GlesOutput>, String>>;

/// One owner-thread handle. Dropping it does not unload the native library.
pub struct LibretroCore {
    exports: Exports,
    path: Option<CString>,
    realtime: bool,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    reject_software_gpu: bool,
    pacing: Pacing,
    log_level: CoreLogLevel,
    initial_disc: Option<(u32, CString)>,
    api: HardwareApi,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    request_window: Option<native::RequestWindow>,
    #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
    request_gles: Option<RequestGles>,
    observer: Option<fn(&CompatibilityReport)>,
    _lease: MutexGuard<'static, Libraries>,
    _owner_thread: PhantomData<Rc<()>>,
}

impl LibretroCore {
    /// Request a surface during hardware negotiation. If headless desktop GL
    /// is unavailable, a preference query can also request the window to probe
    /// Wayland GL. The same window is retained for subsequent negotiation.
    /// Returning None leaves presentation to the ordinary video sink.
    ///
    /// # Safety
    /// The returned window must be dedicated to this session. Its Wayland
    /// display and surface must stay paired, valid and usable on the session
    /// thread while retained. Do not create another renderer until startup
    /// reports no native presenter or teardown has finished.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub unsafe fn request_native_window(
        &mut self,
        request: impl FnOnce() -> Option<NativeWindow> + 'static,
    ) {
        self.request_window = Some(Box::new(request));
    }

    /// Request a host-owned Vulkan surface only if a core asks for Vulkan.
    /// Reject unavailable targets during negotiation so software can take over.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn request_handheld_vulkan(
        &mut self,
        vulkan: impl FnOnce() -> Option<std::sync::Arc<dyn HandheldSurface>> + 'static,
    ) {
        self.api = HardwareApi::HandheldVulkan;
        self.request_window = Some(Box::new(move || vulkan().map(NativeWindow::handheld)));
        #[cfg(feature = "gles")]
        {
            self.request_gles = None;
        }
    }

    /// Request the matching presenter only when a core asks for hardware.
    /// Queries don't change the display. A rejected request may be followed
    /// by a request for a different API or a software fallback. Return `Ok(None)`
    /// for a GLES panel that accepts uploads but cannot share textures, and
    /// `Err` only when no GLES presenter is available.
    #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
    pub fn request_handheld_drivers(
        &mut self,
        prefer_vulkan: bool,
        vulkan: impl FnOnce() -> Option<std::sync::Arc<dyn HandheldSurface>> + 'static,
        gles: impl FnMut() -> Result<Option<GlesOutput>, String> + 'static,
    ) {
        self.request_handheld_vulkan(vulkan);
        self.api = HardwareApi::Handheld { prefer_vulkan };
        self.request_gles = Some(Box::new(gles));
    }

    /// Select the callback before the core can cache it during startup.
    pub fn set_log_level(&mut self, level: CoreLogLevel) {
        self.log_level = level;
    }

    /// Open an explicit filesystem path, validate all required symbols and check the API.
    /// After a successful OS load, even a rejected core remains mapped until process exit.
    ///
    /// # Safety
    ///
    /// The caller must trust the library and its dependencies to execute in this process.
    /// Present symbols must match the public libretro ABI. No exception or panic may
    /// unwind across the C boundary. The core must not reenter inspection, retain
    /// caller-provided output pointers, or access those buffers outside the synchronous
    /// call. It must not race the frontend's reads with unsynchronized writes.
    ///
    /// Metadata must contain valid C booleans and null or readable, NUL-terminated
    /// string pointers. The core must keep the strings valid throughout its lifetime.
    /// For playback, the core must honor the public callback types, buffer lengths
    /// and lifetimes. In particular, command arguments must be valid for the
    /// command, pixel rows and interleaved samples must be readable and immutable
    /// during submission, and frontend strings must not be modified or freed.
    /// Serialization must leave initialized bytes on success. State buffers
    /// are valid only for the synchronous call; restore input is read-only.
    /// Non-null standard and subsystem memory regions must provide the reported count of
    /// initialized, readable bytes in one allocation until the next core call.
    /// They must not alias frontend storage or be accessed asynchronously.
    /// Save RAM, RTC and declared subsystem save storage must additionally
    /// be exclusively writable for restores.
    /// Performance counters must be initialized and exclusively writable during
    /// each register, start or stop callback, including on worker threads.
    /// No callbacks may outlive deinitialization. Symbol names and API version
    /// checks cannot establish these guarantees.
    pub unsafe fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        // SAFETY: forward the caller's contract, without allowing another load.
        unsafe { Self::load(path.as_ref(), false) }
    }

    /// Open one of several trusted cores for sequential sessions in this process.
    /// Reuses the first mapping for a canonical path, even if the file changes.
    /// No other core can be active; this mode cannot be mixed with [Self::open].
    ///
    /// # Safety
    ///
    /// In addition to [Self::open]'s requirements, every library must tolerate
    /// coexistence with the other resident libraries and repeated initialization
    /// on successive owner threads. It must quiesce all session activity, release
    /// resources and reset globals at deinit, including after failed loads.
    pub unsafe fn open_reusable(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        // SAFETY: the caller explicitly accepts the stronger reinitialization contract.
        unsafe { Self::load(path.as_ref(), true) }
    }

    unsafe fn load(path: &Path, reusable: bool) -> Result<Self, CoreError> {
        let path = path.canonicalize().map_err(CoreError::Path)?;
        let mut lease = LIBRARIES.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => CoreError::AlreadyLoaded,
            // A panic while native state is live invalidates our reuse guarantee.
            TryLockError::Poisoned(_) => CoreError::LoaderPoisoned,
        })?;
        if lease.single_use || (!reusable && !lease.mapped.is_empty()) {
            return Err(CoreError::AlreadyLoaded);
        }
        if let Entry::Vacant(entry) = lease.mapped.entry(path.clone()) {
            #[cfg(unix)]
            let loaded = {
                use libloading::os::unix::{self, RTLD_LOCAL, RTLD_NOW};
                // Resolve imports used only by playback now, while we can report load errors.
                // SAFETY: The caller trusts the library and its dependencies to execute.
                unsafe { unix::Library::open(Some(&path), RTLD_NOW | RTLD_LOCAL) }
                    .map(Library::from)
            };
            #[cfg(not(unix))]
            // SAFETY: The caller trusts the library and its dependencies to execute.
            let loaded = unsafe { Library::new(&path) };

            entry.insert(loaded.map_err(CoreError::Load)?);
        }
        lease.single_use = !reusable;
        let library = &lease.mapped[&path];
        // SAFETY: The caller guarantees matching signatures; the library stays mapped.
        let exports = unsafe { resolve(library)? };
        // SAFETY: This export takes no arguments and is valid before initialization.
        let found = unsafe { (exports.retro_api_version)() };
        if found != RETRO_API_VERSION {
            return Err(CoreError::IncompatibleApi {
                expected: RETRO_API_VERSION,
                found,
            });
        }

        Ok(Self {
            exports,
            path: path.to_str().and_then(|s| CString::new(s).ok()),
            realtime: false,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            reject_software_gpu: false,
            pacing: Pacing::Unblocked,
            log_level: CoreLogLevel::default(),
            initial_disc: None,
            api: HardwareApi::Auto,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            request_window: None,
            #[cfg(all(target_os = "linux", feature = "gpu", feature = "gles"))]
            request_gles: None,
            observer: None,
            _lease: lease,
            _owner_thread: PhantomData,
        })
    }

    /// Select which hardware API to offer during content loading.
    pub fn set_hardware_api(&mut self, api: HardwareApi) {
        self.api = api;
    }

    /// Decline known CPU-backed graphics APIs before accepting a hardware
    /// request. This does not prohibit ordinary software video frames. Off by
    /// default so headless and diagnostic hosts can use software drivers.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn set_reject_software_gpu(&mut self, reject: bool) {
        self.reject_software_gpu = reject;
    }

    /// Ask the core to start with a zero-based disc from its playlist, along
    /// with the path it reported for that disc. Cores without this feature, or
    /// whose playlist has changed, start with the first disc as usual.
    pub fn set_initial_disc(&mut self, index: u32, path: &str) {
        self.initial_disc = CString::new(path).ok().map(|path| (index, path));
    }

    /// Report initial pacing. Manual steps always use the frame-time reference.
    pub fn set_pacing(&mut self, pacing: Pacing) {
        self.pacing = pacing;
    }

    /// Use elapsed wall time for frame-time callbacks. By default, unpaced
    /// and single-step hosts deliver the core's reference interval.
    /// Real-time hosts also accept fast-forward overrides and must check
    /// [LibretroSession::fast_forward_override] when choosing frame pacing.
    pub fn set_realtime(&mut self, realtime: bool) {
        self.realtime = realtime;
    }

    /// Collect bounded statistics and deliver them once after teardown, even
    /// if initialization fails. No additional core requests are made.
    pub fn on_compatibility_report(&mut self, observer: fn(&CompatibilityReport)) {
        self.observer = Some(observer);
    }

    /// Copy static metadata. This does not install callbacks or initialize the core.
    pub fn system_info(&self) -> Result<SystemInfo, CoreError> {
        const EMPTY: retro_system_info = retro_system_info {
            library_name: ptr::null(),
            library_version: ptr::null(),
            valid_extensions: ptr::null(),
            need_fullpath: false,
            block_extract: false,
        };
        // Honor the strict reading of retro_get_system_info's static allocation rule.
        static mut OUTPUT: retro_system_info = EMPTY;
        let output = &raw mut OUTPUT;
        // SAFETY: The exclusive lease permits one handle, confined to its owner thread. The open
        // contract rules out reentry and concurrent or deferred access. No reference
        // to OUTPUT is formed. Reset before each synchronous call and copy the result.
        let raw = unsafe {
            output.write(EMPTY);
            (self.exports.retro_get_system_info)(output);
            output.read()
        };

        let extensions = if raw.valid_extensions.is_null() {
            Vec::new()
        } else {
            // SAFETY: The non-null, core-owned string is valid by the open contract.
            unsafe { copy_text(raw.valid_extensions, "valid_extensions")? }
                .split('|')
                .filter(|extension| !extension.is_empty())
                .map(str::to_owned)
                .collect()
        };
        Ok(SystemInfo {
            // SAFETY: Both fields are null or valid strings under the open contract.
            name: unsafe { copy_text(raw.library_name, "library_name")? },
            version: if raw.library_version.is_null() {
                "unknown".to_owned()
            } else {
                // SAFETY: Same guarantee for the version string.
                unsafe { copy_text(raw.library_version, "library_version")? }
            },
            api_version: RETRO_API_VERSION,
            extensions,
            need_fullpath: raw.need_fullpath,
            block_extract: raw.block_extract,
        })
    }
}

unsafe fn copy_text(pointer: *const c_char, field: &'static str) -> Result<String, CoreError> {
    if pointer.is_null() {
        return Err(CoreError::MissingMetadata(field));
    }
    // SAFETY: The caller supplies a readable NUL-terminated string, copied immediately.
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .map(str::to_owned)
        .map_err(|_| CoreError::InvalidEncoding(field))
}

unsafe fn resolve(library: &Library) -> Result<Exports, CoreError> {
    // Use the same identifier for each symbol and its bindgen-derived field type.
    // Missing fields fail compilation when the pinned export table changes.
    macro_rules! exports {
        ($($name:ident),+ $(,)?) => {
            Exports {
                $($name: {
                    let name = stringify!($name);
                    // SAFETY: Each symbol's signature comes from Exports. The caller
                    // guarantees a compatible library that outlives every copied pointer.
                    let symbol = unsafe { library.get::<Option<_>>(name) }
                        .map_err(|source| CoreError::MissingExport { name, source })?;
                    *symbol.lift_option().ok_or(CoreError::NullExport(name))?
                }),+
            }
        };
    }

    Ok(exports!(
        retro_api_version,
        retro_get_system_info,
        retro_set_environment,
        retro_set_video_refresh,
        retro_set_audio_sample,
        retro_set_audio_sample_batch,
        retro_set_input_poll,
        retro_set_input_state,
        retro_init,
        retro_deinit,
        retro_get_system_av_info,
        retro_set_controller_port_device,
        retro_reset,
        retro_run,
        retro_serialize_size,
        retro_serialize,
        retro_unserialize,
        retro_cheat_reset,
        retro_cheat_set,
        retro_load_game,
        retro_load_game_special,
        retro_unload_game,
        retro_get_region,
        retro_get_memory_data,
        retro_get_memory_size,
    ))
}
