use std::ffi::{CStr, c_char};
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use libloading::Library;
use retroflux_libretro_sys::{Exports, RETRO_API_VERSION, retro_system_info};

use crate::{CoreError, SystemInfo};

// A library may register process-lifetime hooks even before retro_init.
static OCCUPIED: AtomicBool = AtomicBool::new(false);

/// One owner-thread handle. Dropping it does not unload the native library.
pub struct LibretroCore {
    exports: Exports,
    _library: ManuallyDrop<Library>,
    _owner_thread: PhantomData<Rc<()>>,
}

impl LibretroCore {
    /// Open an explicit filesystem path, validate all required symbols and check the API.
    /// After a successful OS load, even a rejected core remains mapped until process exit.
    ///
    /// # Safety
    ///
    /// The caller must trust the library and its dependencies to execute in this process.
    /// Present symbols must match the public libretro ABI. In particular, metadata must
    /// contain valid C booleans and null or stable, NUL-terminated string pointers.
    /// Symbol names and API version checks cannot establish these guarantees.
    pub unsafe fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        // Never let a bare filename trigger the platform library search path.
        let path = path.as_ref().canonicalize().map_err(CoreError::Path)?;
        if OCCUPIED.swap(true, Ordering::AcqRel) {
            return Err(CoreError::AlreadyLoaded);
        }

        // SAFETY: The caller accepts execution of this library's initialization code.
        let library = match unsafe { Library::new(&path) } {
            Ok(handle) => ManuallyDrop::new(handle),
            Err(error) => {
                OCCUPIED.store(false, Ordering::Release);
                return Err(CoreError::Load(error));
            }
        };
        // SAFETY: The caller guarantees matching signatures; the library stays mapped.
        let exports = unsafe { resolve(&library)? };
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
            _library: library,
            _owner_thread: PhantomData,
        })
    }

    /// Copy static metadata. This does not install callbacks or initialize the core.
    pub fn system_info(&self) -> Result<SystemInfo, CoreError> {
        let mut raw = retro_system_info {
            library_name: ptr::null(),
            library_version: ptr::null(),
            valid_extensions: ptr::null(),
            need_fullpath: false,
            block_extract: false,
        };
        // SAFETY: The output is initialized and writable. The ABI permits this query
        // before retro_init, and open requires valid pointers for the lifetime of the core.
        unsafe { (self.exports.retro_get_system_info)(&mut raw) };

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
            // SAFETY: Same guarantee for the version string.
            version: unsafe { copy_text(raw.library_version, "library_version")? },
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
