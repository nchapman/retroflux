use std::ffi::{CStr, c_char};
use std::ptr;

use retroflux_sdk::{Emulator, NativeSession};

use super::{Export, Operation, Relaxed, sys};

/// Bind the context-free C callbacks to this invocation of `export_core!`.
pub trait DiscExport {
    type Core: Emulator + 'static;
    fn export() -> &'static Export<Self::Core>;
}

// RetroArch 69a4f0e runloop.c:2194-2225 and disk_control_interface.c:65-115
// copy the table at registration. Register before the saved-index request.
pub(super) fn register<D: DiscExport>(environment: sys::retro_environment_t) {
    let Some(env) = environment else { return };
    let mut version = 0u32;
    let mut table = sys::retro_disk_control_ext_callback {
        get_eject_state: Some(ejected::<D>),
        set_eject_state: Some(set_ejected::<D>),
        get_image_index: Some(index::<D>),
        set_image_index: Some(select::<D>),
        get_num_images: Some(count::<D>),
        // Required by both tables. Fixed playlists return false from these
        // callbacks rather than exposing a null function pointer to hosts.
        add_image_index: Some(add::<D>),
        replace_image_index: Some(replace::<D>),
        set_initial_image: Some(initial::<D>),
        get_image_path: Some(text::<D, true>),
        get_image_label: Some(text::<D, false>),
    };
    // SAFETY: each command receives its matching live output or callback table.
    unsafe {
        if env(
            sys::RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION,
            ptr::from_mut(&mut version).cast(),
        ) && version >= 1
            && env(
                sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE,
                ptr::from_mut(&mut table).cast(),
            )
        {
            return;
        }
        let mut legacy = sys::retro_disk_control_callback {
            get_eject_state: table.get_eject_state,
            set_eject_state: table.set_eject_state,
            get_image_index: table.get_image_index,
            set_image_index: table.set_image_index,
            get_num_images: table.get_num_images,
            add_image_index: table.add_image_index,
            replace_image_index: table.replace_image_index,
        };
        env(
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE,
            ptr::from_mut(&mut legacy).cast(),
        );
    }
}

fn session<D: DiscExport, T: Default>(run: impl FnOnce(&mut NativeSession<D::Core>) -> T) -> T {
    let export = D::export();
    export.call(Operation::Active, |state| {
        let Some(machine) = &mut state.machine else {
            return T::default();
        };
        let result = run(&mut machine.session);
        if machine.session.is_failed() {
            export.failed.store(true, Relaxed);
        }
        result
    })
}

extern "C" fn count<D: DiscExport>() -> u32 {
    session::<D, _>(|s| s.disc_drive().map_or(0, |d| d.count()))
}

extern "C" fn index<D: DiscExport>() -> u32 {
    session::<D, _>(|s| {
        s.disc_drive()
            .map_or(0, |d| d.selected().unwrap_or_else(|| d.count()))
    })
}

extern "C" fn ejected<D: DiscExport>() -> bool {
    session::<D, _>(|s| s.disc_drive().is_some_and(|d| d.ejected()))
}

extern "C" fn set_ejected<D: DiscExport>(open: bool) -> bool {
    session::<D, _>(|s| s.set_disc_ejected(open).is_ok())
}

extern "C" fn select<D: DiscExport>(index: u32) -> bool {
    session::<D, _>(|s| {
        let Some(drive) = s.disc_drive() else {
            return false;
        };
        let selection = (index < drive.count()).then_some(index);
        s.select_disc(selection).is_ok()
    })
}

extern "C" fn add<D: DiscExport>() -> bool {
    session::<D, _>(|s| s.add_disc().is_ok())
}

unsafe extern "C" fn initial<D: DiscExport>(index: u32, path: *const c_char) -> bool {
    D::export().call(Operation::Active, |state| {
        if !state.initialized || state.machine.is_some() || path.is_null() {
            return false;
        }
        // SAFETY: frontend lends a terminated string for this callback only.
        let Ok(path) = unsafe { CStr::from_ptr(path) }.to_str() else {
            return false;
        };
        if path.is_empty() {
            return false;
        }
        state.initial_disc = Some((index, path.into()));
        true
    })
}

unsafe extern "C" fn replace<D: DiscExport>(index: u32, info: *const sys::retro_game_info) -> bool {
    session::<D, _>(|s| {
        // SAFETY: null removes a slot, otherwise a live game info is supplied.
        let Some(game) = (unsafe { info.as_ref() }) else {
            return s.remove_disc(index).is_ok();
        };
        let path = if game.path.is_null() {
            None
        } else {
            // SAFETY: a non-null game path is a live C string for this call.
            let Ok(path) = unsafe { CStr::from_ptr(game.path) }.to_str() else {
                return false;
            };
            Some(path)
        };
        if D::Core::NEED_FULLPATH {
            return path.is_some_and(|p| s.replace_disc_path(index, p).is_ok());
        }
        let data = if game.size == 0 {
            &[]
        } else if game.data.is_null() || game.size > isize::MAX as usize {
            return false;
        } else {
            // SAFETY: as for load, the frontend lends one readable allocation.
            unsafe { std::slice::from_raw_parts(game.data.cast::<u8>(), game.size) }
        };
        s.replace_disc(index, data, path).is_ok()
    })
}

unsafe extern "C" fn text<D: DiscExport, const PATH: bool>(
    index: u32,
    out: *mut c_char,
    len: usize,
) -> bool {
    session::<D, _>(|s| {
        let Some(drive) = s.disc_drive() else {
            return false;
        };
        if index >= drive.count() || out.is_null() {
            return false;
        }
        let Some(value) = drive
            .image(index)
            .and_then(|i| if PATH { i.path } else { i.label })
        else {
            return false;
        };
        if value.is_empty() || value.len() >= len || value.contains('\0') {
            return false;
        }
        // SAFETY: frontend provides disjoint writable space for len bytes;
        // write the entire UTF-8 string plus its terminator or nothing.
        unsafe {
            ptr::copy_nonoverlapping(value.as_ptr(), out.cast(), value.len());
            out.add(value.len()).write(0);
        }
        true
    })
}
