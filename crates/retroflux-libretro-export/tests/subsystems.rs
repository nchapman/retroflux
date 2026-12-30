#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, Firmware, FirmwareRequirement,
    FrameContext, Geometry, Step, Subsystem, SubsystemContent, SubsystemMemory, SubsystemSlot,
};

struct Pair;
impl Emulator for Pair {
    const INFO: CoreInfo = CoreInfo {
        name: "Pair",
        version: "1",
        extensions: &["bin"],
        supports_no_content: false,
    };
    const SUBSYSTEMS: &'static [Subsystem] = &[Subsystem {
        id: 42,
        ident: "pair",
        description: "Paired cartridges",
        slots: &[
            SubsystemSlot {
                description: "Left",
                extensions: &["rom", "bin"],
                required: true,
                need_fullpath: false,
                block_extract: false,
                memory: &[
                    SubsystemMemory {
                        id: 300,
                        extension: "sav",
                    },
                    SubsystemMemory {
                        id: 301,
                        extension: "rtc",
                    },
                ],
            },
            SubsystemSlot {
                description: "Right",
                extensions: &["img"],
                required: false,
                need_fullpath: true,
                block_extract: true,
                memory: &[SubsystemMemory {
                    id: 302,
                    extension: "sav",
                }],
            },
        ],
    }];
    const OPTIONS: &'static [CoreOption] = &[CoreOption {
        key: "link",
        description: "Link",
        values: &["off", "on"],
        default: "off",
    }];
    const FIRMWARE: &'static [FirmwareRequirement] = &[FirmwareRequirement {
        name: "boot.bin",
        size: 1,
        required: true,
    }];
    fn load(_: Content<'_>) -> Result<Self, CoreError> {
        Err("ordinary load".into())
    }
    fn load_subsystem(
        id: u32,
        content: Vec<SubsystemContent<'_>>,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        if id != 42 || options != [("link", "on")] || firmware.get("boot.bin") != Some(&[9][..]) {
            return Err("wrong startup".into());
        }
        match content.as_slice() {
            [SubsystemContent::Bytes([5]), SubsystemContent::Path(file)] if file.size == 2 => {
                assert!(file.source.is_absolute() && file.source.ends_with("right.img"));
                Ok(Self)
            }
            [SubsystemContent::Bytes([5]), SubsystemContent::Missing] => Ok(Self),
            _ => Err("wrong content".into()),
        }
    }
    fn subsystem_memory_bytes(&self, id: u32) -> usize {
        if id == 300 { 2 } else { 1 }
    }
    fn init_subsystem_memory(&self, id: u32, bytes: &mut [u8]) {
        if id == 301 {
            bytes[0] = 2;
        }
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 44100.,
        }
    }
    fn reset(&mut self) {}
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if let Some(right) = frame.subsystem_memory(302) {
            right[0].set(
                frame.subsystem_memory(300).unwrap()[1].get()
                    + frame.subsystem_memory(301).unwrap()[0].get(),
            );
        }
        Ok(Step::Continue)
    }
}

export_core!(Pair, Xrgb1555);

// SAFETY: these signatures match the generated libretro entry points.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game_special(id: u32, info: *const sys::retro_game_info, count: usize) -> bool;
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static DIRECTORY: Cell<*const c_char> = const { Cell::new(ptr::null()) };
    static TABLE: Cell<*const sys::retro_subsystem_info> = const { Cell::new(ptr::null()) };
}

unsafe extern "C" fn poll() {}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: the exporter supplies the command-specific pointer and retains
    // the table. Our response strings live through deinit.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO => TABLE.set(data.cast()),
            sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY => {
                data.cast::<*const c_char>().write(DIRECTORY.get())
            }
            sys::RETRO_ENVIRONMENT_GET_VARIABLE => {
                (*data.cast::<sys::retro_variable>()).value = c"on".as_ptr()
            }
            _ => return false,
        }
    }
    true
}

#[test]
fn registration_and_special_load_share_the_normal_machine_lifecycle() {
    let dir = support::TestDir::new("subsystem");
    let root = CString::new(dir.0.to_str().unwrap()).unwrap();
    DIRECTORY.set(root.as_ptr());
    let path = dir.0.join("right.img");
    std::fs::write(&path, [1, 2]).unwrap();
    let file = CString::new(path.to_str().unwrap()).unwrap();
    let missing = sys::retro_game_info {
        path: ptr::null(),
        data: ptr::null(),
        size: 0,
        meta: ptr::null(),
    };
    let left = sys::retro_game_info {
        data: b"\x05".as_ptr().cast(),
        size: 1,
        ..missing
    };
    let right = sys::retro_game_info {
        path: file.as_ptr(),
        size: usize::MAX,
        ..missing
    };
    // SAFETY: owner-thread calls, live strings, arrays and bytes. Inspect
    // registered metadata before deinit; access live memory only between calls.
    unsafe {
        retro_set_environment(Some(environment));
        assert!(!TABLE.get().is_null());
        let mode = *TABLE.get();
        assert_eq!(mode.id, 42);
        assert_eq!(CStr::from_ptr(mode.ident), c"pair");
        assert!((*TABLE.get().add(1)).ident.is_null());
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        assert_eq!(mode.num_roms, 2);
        let first = *mode.roms;
        let second = *mode.roms.add(1);
        assert!(first.required && !first.need_fullpath && !first.block_extract);
        assert!(!second.required && second.need_fullpath && second.block_extract);
        assert_eq!(CStr::from_ptr(first.valid_extensions), c"rom|bin");
        assert_eq!(first.num_memory, 2);
        assert_eq!((*first.memory.add(1)).type_, 301);
        assert_eq!(CStr::from_ptr((*first.memory.add(1)).extension), c"rtc");
        assert_eq!((*second.memory).type_, 302);
        let games = [left, right];
        assert!(!retro_load_game_special(42, games.as_ptr(), 2));
        std::fs::write(dir.0.join("boot.bin"), [9]).unwrap();
        assert!(!retro_load_game_special(42, ptr::null(), 2));
        assert!(!retro_load_game_special(41, games.as_ptr(), 2));
        assert!(!retro_load_game_special(42, games.as_ptr(), 1));
        for invalid in [
            [missing, right],
            [left, left],
            [sys::retro_game_info { size: 1, ..missing }, right],
            [
                sys::retro_game_info {
                    size: usize::MAX,
                    ..left
                },
                right,
            ],
            [
                left,
                sys::retro_game_info {
                    path: c"relative.img".as_ptr(),
                    ..missing
                },
            ],
        ] {
            assert!(!retro_load_game_special(42, invalid.as_ptr(), 2));
        }
        assert!(retro_load_game_special(42, games.as_ptr(), 2));
        assert!(!retro_load_game_special(42, games.as_ptr(), 2));
        assert_eq!(retro_get_memory_size(300), 2);
        assert_eq!(retro_get_memory_size(301), 1);
        assert_eq!(retro_get_memory_size(302), 1);
        assert!(retro_get_memory_data(303).is_null());
        let a = retro_get_memory_data(300).cast::<u8>();
        let b = retro_get_memory_data(302).cast::<u8>();
        assert!(!a.is_null() && !b.is_null());
        a.add(1).write(40);
        retro_run();
        assert_eq!(retro_get_memory_data(302).cast::<u8>(), b);
        assert_eq!(b.read(), 42);
        retro_unload_game();
        assert!(retro_get_memory_data(300).is_null());
        assert!(retro_load_game_special(42, [left, missing].as_ptr(), 2));
        assert_eq!(retro_get_memory_size(302), 0);
        assert!(retro_get_memory_data(302).is_null());
        retro_unload_game();
        retro_deinit();
    }
}
