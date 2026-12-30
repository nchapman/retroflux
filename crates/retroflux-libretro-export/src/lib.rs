//! Export a synchronous SDK emulator as a libretro core.
//!
//! Enable `gl`, `gles` or `vulkan` to export the corresponding SDK renderers. The
//! frontend must supply a current matching context during reset, frame and
//! destroy, valid GL entry points or a complete Vulkan v5 interface, and
//! retire all uses of a sync index before its wait returns. Invoke context
//! callbacks on the owner thread before deinit, between core calls or during
//! the AV updates described below. A reset without destroy revokes the previous
//! generation without driver cleanup.
//!
//! At load and on option updates, a `GET_VARIABLE` value outside the declared
//! choices (including invalid UTF-8) selects the declared default. An unsupported
//! query or null result leaves the current selection unchanged. Errors from the
//! emulator's option hook still fail the load or stop the running session.
//!
//! Cores declaring [`retroflux_sdk::Emulator::FIRMWARE`] query `GET_SYSTEM_DIRECTORY`
//! once per load. Supply a trusted, stable, absolute UTF-8 directory containing
//! the exact declared filenames (regular files only, no symlinks). For files marked
//! [`retroflux_sdk::FirmwareRequirement::beside_content`], an absolute UTF-8 game
//! path without `..` selects another trusted, stable directory to check first,
//! even for byte loads. Supply a live C string or null for the byte-mode path.
//! No-content and subsystem loads use only the system directory. An unsupported
//! query, null or empty result means no system directory. Only absence permits
//! fallback. Absent optional files are skipped; malformed files and missing
//! required files fail load and report through `GET_LOG_INTERFACE` or stderr.
//!
//! At load, cores whose input descriptors exclusively name standard joypad
//! buttons on consecutive ports starting at zero advertise one RetroPad per
//! port via `SET_CONTROLLER_INFO`. Explicit `Emulator::JOYPAD_PORTS` overrides
//! inference for mixed digital/analog pads and disconnected ports. Frontends may ignore this optional command.
//!
//! # Safety contract for the frontend
//! Follow the pinned libretro ABI. Make stateful calls serially on one thread
//! from callback registration through deinit, without unrelated reentry.
//! During `SET_SYSTEM_AV_INFO` or `SET_GEOMETRY`, the frontend may synchronously
//! destroy and reset a negotiated context. An interrupted draw is skipped until
//! the session prepares the new generation. During
//! `SET_SYSTEM_AV_INFO` only, a nested `retro_set_environment` with a non-null
//! callback may probe no-content support without replacing the live callback.
//! Registered callbacks must remain callable through deinit, not unwind, and
//! consume borrowed data before returning. Supply writable aligned output structs
//! and readable game info with immutable bytes valid for the load call.
//! For `need_fullpath` instead
//! supply a live NUL-terminated absolute UTF-8 path to a stable regular file;
//! data and size are ignored. GET_VARIABLE and
//! GET_SYSTEM_DIRECTORY must return null
//! or a readable, NUL-terminated string valid until the next environment call.
//! State buffers need only byte alignment. Supply one disjoint allocation range
//! of the declared length, exclusively writable for serialize or initialized and
//! immutable for unserialize. Neither may alias core storage (including save RAM and RTC).
//! Access save RAM, RTC and subsystem memory only between calls on the owner thread, within
//! the reported size and before unload or deinit.
//!
//! Explicit live system/video RAM and mapped memory may be retained until unload
//! or deinit. Read only in bounds between calls on the owner thread. Never free,
//! modify or concurrently access mapped bytes. Copy the map header during registration.
//! Otherwise system/video RAM are independent observation snapshots. Query the size
//! then the data for each read. Read only the reported bytes on the owner
//! thread before the next core call; never retain the pointer. Each data
//! query refreshes the snapshot, including after reset or state restore.
//! Writes do not affect the emulator. Only load trusted native code.

#[allow(unsafe_code)]
mod ffi;
mod geometry;

pub use retroflux_sdk::VideoGeometry;

#[doc(hidden)]
pub use ffi::{Callback, DiscExport, Export, State};
#[doc(hidden)]
pub use retroflux_core::PixelFormat;
#[doc(hidden)]
pub use retroflux_libretro_sys as sys;

/// Invoke once at crate scope in a dedicated `cdylib` with no other provider
/// of `retro_*` symbols. The format must match every frame submitted by the
/// emulator (`Rgb565`, `Xrgb1555` or `Xrgb8888`). See the crate safety contract.
///
/// For cores with `Emulator::VIDEO`, use `export_core!(MyCore)` to inherit
/// the declared backends and optional pixel fallback. An explicit format
/// cannot add or change a declared fallback.
///
/// Optionally pass a constant [`VideoGeometry`] to reserve a larger framebuffer:
/// `export_core!(MyCore, Rgb565, geometry = VideoGeometry::bounded(512, 239).with_base_width(256));`.
/// The emulator must still configure each new frame size before submitting it.
/// Only changes to the advertised geometry, aspect or timing reach the frontend.
#[macro_export]
macro_rules! export_core {
    ($emulator:ty, $format:ident $(, geometry = $geometry:expr)? $(,)?) => {
        $crate::export_core!(@export $emulator, Some($crate::PixelFormat::$format) $(, geometry = $geometry)?);
    };
    ($emulator:ty $(, geometry = $geometry:expr)? $(,)?) => {
        $crate::export_core!(@export $emulator, None $(, geometry = $geometry)?);
    };
    (@export $emulator:ty, $format:expr $(, geometry = $geometry:expr)?) => {
        const _: () = {
            use $crate::{sys, Callback};
            use std::ffi::{c_char, c_void};
            std::thread_local! {
                static STATE: std::cell::RefCell<$crate::State<$emulator>> = Default::default();
            }
            struct __RetrofluxDiscCallbacks;
            impl $crate::DiscExport for __RetrofluxDiscCallbacks {
                type Core = $emulator;
                fn export() -> &'static $crate::Export<Self::Core> { &CORE }
            }
            extern "C" fn context_reset() { CORE.context_reset() }
            extern "C" fn context_destroy() { CORE.context_destroy() }
            // SAFETY: STATE is private to this one static export instance.
            #[allow(unsafe_code)]
            static CORE: $crate::Export<$emulator> =
                unsafe { $crate::Export::new(&STATE, $format, context_reset, context_destroy) }
                    $(.with_geometry($geometry))?;

            $crate::libretro_symbols! {
                retro_api_version() -> u32 { sys::RETRO_API_VERSION }
                retro_get_system_info(info: *mut sys::retro_system_info) -> () {
                    // SAFETY: caller supplies writable system info per the ABI.
                    unsafe { CORE.system_info(info) }
                }
                retro_get_system_av_info(info: *mut sys::retro_system_av_info) -> () {
                    // SAFETY: caller supplies writable AV info per the ABI.
                    unsafe { CORE.av_info(info) }
                }
                retro_set_environment(cb: sys::retro_environment_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Environment(cb)) }
                }
                retro_set_video_refresh(cb: sys::retro_video_refresh_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Video(cb)) }
                }
                retro_set_audio_sample(cb: sys::retro_audio_sample_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Sample(cb)) }
                }
                retro_set_audio_sample_batch(cb: sys::retro_audio_sample_batch_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Batch(cb)) }
                }
                retro_set_input_poll(cb: sys::retro_input_poll_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Poll(cb)) }
                }
                retro_set_input_state(cb: sys::retro_input_state_t) -> () {
                    // SAFETY: registered callbacks are valid through deinit.
                    unsafe { CORE.register(Callback::Input(cb)) }
                }
                retro_init() -> () { CORE.init::<__RetrofluxDiscCallbacks>() }
                retro_deinit() -> () { CORE.deinit() }
                retro_load_game(game: *const sys::retro_game_info) -> bool {
                    // SAFETY: caller supplies readable game info and bytes or null.
                    unsafe { CORE.load(game, None) }
                }
                retro_unload_game() -> () { CORE.unload() }
                retro_reset() -> () { CORE.reset() }
                retro_run() -> () { CORE.run() }
                retro_set_controller_port_device(port: u32, device: u32) -> () {
                    CORE.controller(port, device)
                }
                retro_get_region() -> u32 { CORE.region() }
                retro_serialize_size() -> usize { CORE.serialize_size() }
                retro_serialize(data: *mut c_void, len: usize) -> bool {
                    // SAFETY: caller supplies disjoint writable storage or null.
                    unsafe { CORE.serialize(data, len) }
                }
                retro_unserialize(data: *const c_void, len: usize) -> bool {
                    // SAFETY: caller supplies disjoint immutable bytes or null.
                    unsafe { CORE.unserialize(data, len) }
                }
                retro_cheat_reset() -> () { CORE.cheat_reset() }
                retro_cheat_set(index: u32, enabled: bool, code: *const c_char) -> () {
                    // SAFETY: caller supplies a live C string or null.
                    unsafe { CORE.cheat_set(index, enabled, code) }
                }
                retro_load_game_special(kind: u32, info: *const sys::retro_game_info, count: usize) -> bool {
                    // SAFETY: caller supplies one game info per slot under the load contract.
                    unsafe { CORE.load(info, Some((kind, count))) }
                }
                retro_get_memory_data(id: u32) -> *mut c_void { CORE.memory_data(id) }
                retro_get_memory_size(id: u32) -> usize { CORE.memory_size(id) }
            }
        };
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! libretro_symbols {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $result:ty $body:block)*) => {
        $(
            // SAFETY: one invocation per dedicated cdylib owns these ABI symbols.
            #[allow(unsafe_code)]
            #[unsafe(no_mangle)]
            unsafe extern "C" fn $name($($arg: $ty),*) -> $result $body
        )*
        // Check completeness and signatures against the pinned bindings.
        const _: $crate::sys::Exports = $crate::sys::Exports { $($name),* };
    };
}
