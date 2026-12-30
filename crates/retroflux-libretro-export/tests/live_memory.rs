//! A frontend that keeps its RAM pointers instead of querying every frame.
#![allow(unsafe_code)]

use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LiveMemory, LoadConfig,
    LoadContent, MemoryDescriptor, MemoryFlags, MemoryLayout, MemorySource, MemoryWidth, Step,
};

struct Machine {
    ram: LiveMemory,
    video: LiveMemory,
}
impl Machine {
    fn set(&self, value: u8) {
        self.ram.cells()[2].set(value);
        self.video.cells()[0].set(!value);
    }
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "live",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const SAVE_RAM_BYTES: usize = 2;
    const STATE_BYTES: usize = 1;
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            ram: LiveMemory::new(8),
            video: LiveMemory::new(1),
        })
    }
    fn system_ram(&self) -> &[u8] {
        if LEGACY.get() == Some(sys::RETRO_MEMORY_SYSTEM_RAM) {
            return &[1];
        }
        panic!("a live system view must bypass the snapshot hook")
    }
    fn video_ram(&self) -> &[u8] {
        if LEGACY.get() == Some(sys::RETRO_MEMORY_VIDEO_RAM) {
            return &[1];
        }
        panic!("a live video view must bypass the snapshot hook")
    }
    fn memory_layout(&self) -> MemoryLayout {
        if let Some(id) = LEGACY.get() {
            return MemoryLayout {
                system: (id != sys::RETRO_MEMORY_SYSTEM_RAM).then(|| self.ram.clone()),
                video: (id != sys::RETRO_MEMORY_VIDEO_RAM).then(|| self.video.clone()),
                achievements: DECLARATION.get(),
                ..Default::default()
            };
        }
        let chip = MemoryDescriptor {
            source: MemorySource::Live(self.ram.clone()),
            space: "CPU",
            start: 0x80,
            select: 0xf0,
            disconnect: 2,
            offset: if INVALID.get() { 8 } else { 2 },
            len: 4,
            flags: MemoryFlags {
                big_endian: true,
                system_ram: CHEAT_SEARCH.get(),
                alignment: MemoryWidth::Two,
                minimum_size: MemoryWidth::Four,
                ..Default::default()
            },
        };
        let alias = MemoryDescriptor {
            start: 0x90,
            offset: 1,
            ..chip.clone()
        };
        let save = MemoryDescriptor {
            source: MemorySource::SaveRam,
            start: 0x10,
            len: 2,
            ..Default::default()
        };
        let hole = MemoryDescriptor {
            start: 0x30,
            len: 1,
            ..Default::default()
        };
        MemoryLayout {
            system: Some(self.ram.clone()),
            video: Some(self.video.clone()),
            descriptors: vec![chip, save, hole, alias],
            achievements: DECLARATION.get(),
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
            sample_rate_hz: 48000.,
        }
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.set(self.ram.cells()[2].get() + 1);
        Ok(Step::Continue)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        self.set(0);
        Ok(())
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = self.ram.cells()[2].get();
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.set(bytes[0]);
        Ok(())
    }
}

export_core!(Machine, Xrgb1555);

// SAFETY: signatures match the generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_run();
    fn retro_reset();
    fn retro_unserialize(data: *const c_void, len: usize) -> bool;
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static LEGACY: Cell<Option<u32>> = const { Cell::new(None) };
    static CHEAT_SEARCH: Cell<bool> = const { Cell::new(true) };
    static INVALID: Cell<bool> = const { Cell::new(true) };
    static DECLARATION: Cell<Option<bool>> = const { Cell::new(None) };
    static RECEIVED: Cell<Option<bool>> = const { Cell::new(None) };
    static LOG_QUERIES: Cell<usize> = const { Cell::new(0) };
    static MAP: Cell<Option<sys::retro_memory_map>> = const { Cell::new(None) };
}
unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: read the corresponding ABI input only during the command.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE => LOG_QUERIES.set(LOG_QUERIES.get() + 1),
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => return true,
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_ACHIEVEMENTS => {
                RECEIVED.set(Some(*data.cast::<bool>()))
            }
            sys::RETRO_ENVIRONMENT_SET_MEMORY_MAPS => {
                MAP.set(Some(*data.cast::<sys::retro_memory_map>()))
            }
            _ => {}
        }
    }
    // Both declarations are optional; lack of frontend support must not fail load.
    false
}
extern "C" fn poll() {}

#[test]
fn retained_bytes_and_per_load_declarations() {
    // SAFETY: sole owner, synchronous callbacks. Read only validated spans
    // between calls while loaded; state input does not alias the live memory.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        assert!(!retro_load_game(ptr::null()));
        assert!(MAP.get().is_none());
        assert_eq!(RECEIVED.get(), None);
        assert_eq!(LOG_QUERIES.take(), 1, "diagnose invalid machine");
        INVALID.set(false);
        for declaration in [Some(true), Some(false), None] {
            DECLARATION.set(declaration);
            assert!(retro_load_game(ptr::null()));
            assert_eq!(RECEIVED.take(), declaration);
            assert_eq!(LOG_QUERIES.take(), 1, "warn about SYSTEM_RAM offsets");
            let map = MAP.take().unwrap();
            assert_eq!(map.num_descriptors, 4);
            let system = retro_get_memory_data(sys::RETRO_MEMORY_SYSTEM_RAM);
            let video = retro_get_memory_data(sys::RETRO_MEMORY_VIDEO_RAM);
            assert_eq!(retro_get_memory_size(sys::RETRO_MEMORY_SYSTEM_RAM), 8);
            assert_eq!(retro_get_memory_size(sys::RETRO_MEMORY_VIDEO_RAM), 1);
            assert!(!system.is_null() && !video.is_null());
            let chip = *map.descriptors;
            assert_eq!(chip.ptr, system);
            let alias = *map.descriptors.add(3);
            assert_eq!(alias.ptr, chip.ptr);
            assert_eq!(alias.offset, 1);
            assert_eq!(
                (
                    chip.start,
                    chip.select,
                    chip.disconnect,
                    chip.offset,
                    chip.len
                ),
                (0x80, 0xf0, 2, 2, 4)
            );
            assert_eq!(
                chip.flags,
                u64::from(
                    sys::RETRO_MEMDESC_BIGENDIAN
                        | sys::RETRO_MEMDESC_SYSTEM_RAM
                        | sys::RETRO_MEMDESC_ALIGN_2
                        | sys::RETRO_MEMDESC_MINSIZE_4
                )
            );
            assert_eq!(
                (*map.descriptors.add(1)).ptr,
                retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM)
            );
            assert!((*map.descriptors.add(2)).ptr.is_null());
            let read = || (*system.cast::<u8>().add(chip.offset), *video.cast::<u8>());
            retro_run();
            assert_eq!(read(), (1, !1));
            retro_run();
            assert_eq!(read(), (2, !2));
            assert!(retro_unserialize(ptr::from_ref(&9u8).cast(), 1));
            assert_eq!(read(), (9, !9));
            retro_reset();
            assert_eq!(read(), (0, !0));
            assert_eq!(CStr::from_ptr((*map.descriptors).addrspace), c"CPU");
            assert_eq!(retro_get_memory_data(sys::RETRO_MEMORY_SYSTEM_RAM), system);
            retro_unload_game();
            assert!(retro_get_memory_data(sys::RETRO_MEMORY_SYSTEM_RAM).is_null());
        }
        // Non-system descriptors can also use offsets, without triggering
        // the cheat-search warning.
        CHEAT_SEARCH.set(false);
        assert!(retro_load_game(ptr::null()));
        assert_eq!(MAP.take().unwrap().num_descriptors, 4);
        assert_eq!(LOG_QUERIES.get(), 0);
        retro_unload_game();

        for id in [sys::RETRO_MEMORY_SYSTEM_RAM, sys::RETRO_MEMORY_VIDEO_RAM] {
            LEGACY.set(Some(id));
            DECLARATION.set(Some(true));
            assert!(!retro_load_game(ptr::null()));
            assert_eq!(LOG_QUERIES.take(), 1, "diagnose conflicting views");
            assert_eq!(RECEIVED.get(), None);
            DECLARATION.set(Some(false));
            assert!(retro_load_game(ptr::null()));
            assert_eq!(RECEIVED.take(), Some(false));
            assert_eq!(retro_get_memory_size(id), 1);
            retro_unload_game();
        }
        assert_eq!(LOG_QUERIES.get(), 0);
        retro_deinit();
    }
}
