//! Independent declarations from libretro.h. Both descriptor tables and their
//! nested arrays are local to registration, not static fixture data.
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use super::abi::GameInfo;
use super::{Core, trace, with_core};

const SET_SUBSYSTEM_INFO: u32 = 34;
const SET_CONTENT_INFO_OVERRIDE: u32 = 65;
const GET_GAME_INFO_EXT: u32 = 66;

#[repr(C)]
struct Memory {
    extension: *const c_char,
    id: u32,
}

#[repr(C)]
struct Rom {
    desc: *const c_char,
    extensions: *const c_char,
    fullpath: bool,
    block_extract: bool,
    required: bool,
    memory: *const Memory,
    count: u32,
}

#[repr(C)]
#[derive(Default)]
struct Subsystem {
    desc: *const c_char,
    ident: *const c_char,
    roms: *const Rom,
    count: u32,
    id: u32,
}

#[repr(C)]
#[derive(Default)]
struct Override {
    extensions: *const c_char,
    fullpath: bool,
    persistent: bool,
}

#[repr(C)]
struct Extended {
    full_path: *const c_char,
    archive_path: *const c_char,
    archive_file: *const c_char,
    dir: *const c_char,
    name: *const c_char,
    ext: *const c_char,
    meta: *const c_char,
    data: *const c_void,
    size: usize,
    archived: bool,
    persistent: bool,
}

impl Core {
    pub(super) fn register_subsystem(&self) {
        let mut ident = *b"link\0";
        let mut suffix = *b"sav\0";
        let memory = [0, 257, 258, 259].map(|id| Memory {
            extension: suffix.as_ptr().cast(),
            id,
        });
        let roms = [
            Rom {
                desc: c"Left".as_ptr(),
                extensions: c"cart".as_ptr(),
                fullpath: true,
                block_extract: false,
                required: true,
                memory: &memory[0],
                count: 1,
            },
            Rom {
                desc: c"Adapter".as_ptr(),
                extensions: c"zip".as_ptr(),
                fullpath: false,
                block_extract: true,
                required: false,
                memory: &memory[1],
                count: 1,
            },
            Rom {
                desc: c"Right".as_ptr(),
                extensions: c"rom".as_ptr(),
                fullpath: false,
                block_extract: false,
                required: true,
                memory: memory[2..].as_ptr(),
                count: 2,
            },
        ];
        let mut systems = [
            Subsystem {
                desc: c"Linked".as_ptr(),
                ident: ident.as_ptr().cast(),
                roms: roms.as_ptr(),
                count: 3,
                id: 42,
            },
            Subsystem::default(),
        ];
        assert!(self.request(SET_SUBSYSTEM_INFO, &mut systems));
        ident.fill(0);
        suffix.fill(0);
        let mut overrides = [
            Override {
                extensions: c"cart".as_ptr(),
                fullpath: false,
                persistent: true,
            },
            Override {
                extensions: c"rom|cart".as_ptr(),
                fullpath: true,
                persistent: false,
            },
            Override::default(),
        ];
        assert!(self.request(SET_CONTENT_INFO_OVERRIDE, &mut overrides));
    }
}

#[unsafe(no_mangle)]
extern "C" fn retro_load_game_special(id: u32, info: *const GameInfo, count: usize) -> bool {
    with_core(|core| {
        if !core.scenario.starts_with("save-subsystem") {
            return false;
        }
        trace("special");
        assert_eq!((id, count), (42, 3));
        let mut ext = ptr::null::<Extended>();
        assert!(core.request(GET_GAME_INFO_EXT, &mut ext));
        assert!(!info.is_null() && !ext.is_null());
        // SAFETY: Both arrays are borrowed for this call with one entry per slot.
        let (games, extended) = unsafe {
            (
                std::slice::from_raw_parts(info, count),
                std::slice::from_raw_parts(ext, count),
            )
        };
        for (game, extra) in games.iter().zip(extended) {
            assert_eq!(
                (game.path, game.data, game.size, game.meta),
                (extra.full_path, extra.data, extra.size, extra.meta)
            );
        }
        let left = &extended[0];
        assert!(left.persistent && !left.data.is_null() && left.size > 0);
        // SAFETY: Present entries have NUL-terminated extension strings.
        let extension = unsafe { CStr::from_ptr(left.ext) };
        assert_eq!(extension, c"cart");
        if left.archived {
            assert!(!left.archive_path.is_null() && !left.archive_file.is_null());
            trace("archived");
        }
        core.persistent = left.data.cast();
        let gap = &extended[1];
        if gap.full_path.is_null() {
            assert!(gap.data.is_null() && gap.size == 0 && gap.meta.is_null());
            assert!(
                gap.archive_path.is_null()
                    && gap.archive_file.is_null()
                    && gap.dir.is_null()
                    && gap.name.is_null()
                    && gap.ext.is_null()
            );
            assert!(!gap.archived && !gap.persistent);
            trace("gap");
        } else {
            assert!(!gap.archived && !gap.data.is_null() && gap.size > 0);
        }
        let right = &extended[2];
        assert!(right.data.is_null() && right.size == 0 && !right.persistent);
        assert!(!right.full_path.is_null());
        // SAFETY: A full-path entry carries a valid C string during load.
        let path = unsafe { CStr::from_ptr(right.full_path) }.to_str().unwrap();
        trace(&format!("right={:?}", std::fs::read(path).unwrap()));
        core.observation.loaded = core.scenario != "save-subsystem-reject";
        core.observation.loaded
    })
}
