//! Even fixed playlists need callable edit callbacks in both ABI tables.
#![allow(unsafe_code)]

#[path = "../../../tests/support/discs.rs"]
mod fixture;

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;

use retroflux_libretro_export::{export_core, sys};

export_core!(fixture::Changer<false>, Xrgb1555);

// SAFETY: declarations match the generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static EXT: Cell<Option<sys::retro_disk_control_ext_callback>> = const { Cell::new(None) };
    static LEGACY: Cell<Option<sys::retro_disk_control_callback>> = const { Cell::new(None) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: the environment command identifies the live payload type. Copy
    // both callback tables synchronously, as RetroArch does.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => true,
            sys::RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION => {
                data.cast::<u32>().write(1);
                true
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                EXT.set(Some(*data.cast()));
                false
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE => {
                LEGACY.set(Some(*data.cast()));
                true
            }
            _ => false,
        }
    }
}

#[test]
fn fixed_playlist_rejects_edits_in_both_tables() {
    // SAFETY: one owner; the environment copies each table during registration.
    unsafe {
        retro_set_environment(Some(environment));
        retro_init();
        let ext = EXT.take().unwrap();
        let legacy = LEGACY.take().unwrap();
        assert!(retro_load_game(ptr::null()));
        assert!(legacy.set_eject_state.unwrap()(true));
        let count = legacy.get_num_images.unwrap()();
        let image = sys::retro_game_info {
            path: ptr::null(),
            data: b"new".as_ptr().cast(),
            size: 3,
            meta: ptr::null(),
        };
        for (add, replace) in [
            (ext.add_image_index, ext.replace_image_index),
            (legacy.add_image_index, legacy.replace_image_index),
        ] {
            assert!(!add.unwrap()());
            assert!(!replace.unwrap()(0, &image));
            assert!(!replace.unwrap()(0, ptr::null()));
            assert_eq!(legacy.get_num_images.unwrap()(), count);
        }
        assert!(legacy.set_image_index.unwrap()(1));
        assert_eq!(legacy.get_image_index.unwrap()(), 1);
        retro_unload_game();
        retro_deinit();
    }
}
