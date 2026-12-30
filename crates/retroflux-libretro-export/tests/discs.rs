//! Drive control through the generated ABI, including pre-load negotiation.
#![allow(unsafe_code)]

#[path = "../../../tests/support/discs.rs"]
mod fixture;

use std::cell::Cell;
use std::ffi::{CString, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};

export_core!(fixture::Changer<false, true>, Xrgb1555);

// SAFETY: declarations match the generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
    fn retro_get_memory_data(id: u32) -> *mut c_void;
}

thread_local! {
    static EXT: Cell<Option<sys::retro_disk_control_ext_callback>> = const { Cell::new(None) };
    static LEGACY: Cell<Option<sys::retro_disk_control_callback>> = const { Cell::new(None) };
}

unsafe extern "C" fn environment<const VERSION: u32, const ACCEPT: bool>(
    cmd: u32,
    data: *mut c_void,
) -> bool {
    // SAFETY: the environment command identifies the live payload type. Copy
    // both callback tables synchronously, as RetroArch does.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => true,
            sys::RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION => {
                data.cast::<u32>().write(VERSION);
                VERSION != u32::MAX
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                EXT.set(Some(*data.cast()));
                ACCEPT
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
fn generated_drive_callbacks() {
    // SAFETY: one owner, live C strings and borrowed storage for each call.
    // Negative cases pass null or invalid lengths, not dangling allocations.
    unsafe {
        extern "C" fn poll() {}
        retro_set_environment(Some(environment::<1, true>));
        retro_set_input_poll(Some(poll));
        assert!(EXT.get().is_none());
        retro_init();
        assert!(LEGACY.get().is_none());
        let t = EXT.take().unwrap();
        let initial = t.set_initial_image.unwrap();
        let count = t.get_num_images.unwrap();
        let index = t.get_image_index.unwrap();
        let select = t.set_image_index.unwrap();
        let open = t.set_eject_state.unwrap();
        let ejected = t.get_eject_state.unwrap();
        let replace = t.replace_image_index.unwrap();
        let add = t.add_image_index.unwrap();
        let path = t.get_image_path.unwrap();
        let label = t.get_image_label.unwrap();
        assert_eq!(count(), 0);
        assert!(!open(true));
        assert!(!initial(1, ptr::null()));
        assert!(!initial(1, c"".as_ptr()));
        assert!(!initial(1, c"\xff".as_ptr()));
        {
            let saved = CString::new("two.bin").unwrap();
            assert!(initial(1, saved.as_ptr()));
        }
        assert!(retro_load_game(ptr::null()));
        assert_eq!(count(), 2);
        assert_eq!(index(), 1);
        assert!(!initial(0, c"one.bin".as_ptr()));
        retro_run();
        let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        assert!(!ram.is_null());
        assert_eq!(*ram, 1);
        let mut buf = [0x55u8; 9];
        let out = buf.as_mut_ptr().cast();
        assert!(!path(1, ptr::null_mut(), 9));
        assert!(!path(1, out, 0));
        assert!(!path(1, out, 7));
        assert!(!label(2, out, 9));
        assert_eq!(buf, [0x55; 9]);
        assert!(path(1, out, 8));
        assert_eq!(&buf, b"two.bin\0U");
        assert!(label(0, out, 7));
        assert_eq!(&buf[..7], "Début\0".as_bytes());
        assert!(!select(1));
        assert!(!replace(0, ptr::null()));
        assert!(open(true) && open(true) && ejected());
        assert!(select(1));
        assert!(select(u32::MAX));
        assert_eq!(index(), count());
        assert!(open(false) && !ejected());
        assert_eq!(index(), count());
        assert!(open(true) && add());
        assert_eq!(count(), 3);
        assert!(!select(2));
        assert!(!label(2, out, 9));
        // RetroArch append supplies only the path, not the image bytes.
        let mut game = sys::retro_game_info {
            path: c"new.bin".as_ptr(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(!replace(2, &game));
        assert_eq!(count(), 3);
        assert!(!select(2));
        assert!(!path(2, out, 9));
        game.size = 4;
        assert!(!replace(2, &game));
        game.data = b"busy".as_ptr().cast();
        game.size = usize::MAX;
        assert!(!replace(2, &game));
        game.size = 4;
        assert!(!replace(3, &game));
        assert!(replace(2, &game) && select(2));
        assert!(!open(false) && ejected());
        assert!(replace(0, ptr::null()));
        assert_eq!(index(), 1);
        assert_eq!(count(), 2);
        assert!(path(1, out, 9));
        assert_eq!(&buf[..8], b"new.bin\0");
        game.data = b"a\0bc".as_ptr().cast();
        assert!(replace(1, &game));
        assert!(!label(1, out, 9));
        assert!(replace(1, ptr::null()));
        assert_eq!(index(), count());
        assert!(open(false));
        retro_unload_game();
        assert!(!add());
        assert_eq!(count(), 0);
        for (i, p) in [(1, c"stale.bin"), (99, c"two.bin")] {
            assert!(initial(i, p.as_ptr()));
            assert!(retro_load_game(ptr::null()));
            assert_eq!(index(), 0);
            retro_unload_game();
        }
        assert!(initial(1, c"two.bin".as_ptr()));
        game.data = ptr::null();
        assert!(!retro_load_game(&game));
        assert!(retro_load_game(ptr::null()));
        assert_eq!(index(), 0);
        retro_unload_game();
        game.size = 0;
        assert!(initial(1, c"two.bin".as_ptr()));
        assert!(retro_load_game(&game)); // Loaded machine has no drive.
        assert_eq!(count(), 0);
        assert!(!open(true));
        retro_unload_game();
        retro_deinit();

        for (env, tried_ext) in [
            (
                environment::<0, true> as unsafe extern "C" fn(u32, *mut c_void) -> bool,
                false,
            ),
            (environment::<{ u32::MAX }, true>, false),
            (environment::<1, false>, true),
        ] {
            retro_set_environment(Some(env));
            retro_init();
            assert_eq!(EXT.take().is_some(), tried_ext);
            let t = LEGACY.take().unwrap();
            assert!(retro_load_game(ptr::null()));
            assert_eq!(t.get_num_images.unwrap()(), 2);
            assert!(t.set_eject_state.unwrap()(true));
            assert!(t.get_eject_state.unwrap()());
            assert!(t.add_image_index.unwrap()());
            game.data = b"ok".as_ptr().cast();
            game.size = 2;
            assert!(t.replace_image_index.unwrap()(2, &game));
            assert!(t.set_image_index.unwrap()(2));
            assert_eq!(t.get_image_index.unwrap()(), 2);
            retro_unload_game();
            retro_deinit();
        }
    }
}
