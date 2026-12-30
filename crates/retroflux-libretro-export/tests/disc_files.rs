//! RetroArch's append workflow supplies a path without reading the image.
#![allow(unsafe_code)]

#[path = "../../../tests/support/discs.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::cell::Cell;
use std::ffi::{CString, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};

export_core!(fixture::Changer<true>, Xrgb1555);

// SAFETY: these signatures match the generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static TABLE: Cell<Option<sys::retro_disk_control_ext_callback>> = const { Cell::new(None) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: command selects the live payload supplied by the SDK export.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => true,
            sys::RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION => {
                data.cast::<u32>().write(1);
                true
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                TABLE.set(Some(*data.cast()));
                true
            }
            _ => false,
        }
    }
}

#[test]
fn append_by_path_ignores_data_and_size() {
    let dir = support::TestDir::new("append");
    let path = dir.0.join("three.bin");
    std::fs::write(&path, b"third").unwrap();
    let name = CString::new(path.to_str().unwrap()).unwrap();
    let mut info = sys::retro_game_info {
        path: ptr::null(),
        data: ptr::null(),
        size: usize::MAX,
        meta: ptr::null(),
    };
    // SAFETY: one owner; game info and paths live through each call, data
    // and size are unused for need_fullpath, output has six writable bytes.
    unsafe {
        retro_set_environment(Some(environment));
        retro_init();
        let table = TABLE.take().unwrap();
        assert!(retro_load_game(ptr::null()));
        assert!(table.set_eject_state.unwrap()(true));
        assert!(table.add_image_index.unwrap()());
        let index = table.get_num_images.unwrap()() - 1;
        let replace = table.replace_image_index.unwrap();
        assert!(!replace(index, &info));
        info.path = c"relative.bin".as_ptr();
        assert!(!replace(index, &info));
        info.path = name.as_ptr();
        assert!(replace(index, &info));
        assert!(table.set_image_index.unwrap()(index));
        assert!(table.set_eject_state.unwrap()(false));
        let mut buf = [0u8; 6];
        assert!(table.get_image_label.unwrap()(
            index,
            buf.as_mut_ptr().cast(),
            buf.len()
        ));
        assert_eq!(&buf, b"third\0");
        retro_unload_game();
        retro_deinit();
    }
}
