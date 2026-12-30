use std::ffi::CString;
use std::ptr;

use retroflux_sdk::{Emulator, MemoryFlags, MemoryWidth, NativeSession};

use crate::sys;

// RetroArch 69a4f0e runloop.c copies descriptors shallowly. Retain their names
// and the table through unload, along with the shared live buffers.
pub(super) struct RegisteredMap {
    map: retroflux_sdk::MemoryMap,
    _names: Vec<CString>,
    descriptors: Vec<sys::retro_memory_descriptor>,
}

impl RegisteredMap {
    pub fn new<E: Emulator>(session: &NativeSession<E>) -> Option<Self> {
        let mut names = Vec::new();
        let mut descriptors = Vec::new();
        let map = session.memory_map().ok()?;
        let view = map.view(session).ok()?;
        for (index, d) in map.layout().descriptors.iter().enumerate() {
            let addrspace = if d.space.is_empty() {
                ptr::null()
            } else {
                let name = CString::new(d.space).ok()?;
                let address = name.as_ptr();
                names.push(name);
                address
            };
            // Keep the allocation base even for offset aliases (libretro.h).
            let ptr = view
                .backing(index)
                .map_or(ptr::null_mut(), |cells| cells.as_ptr().cast_mut().cast());
            descriptors.push(sys::retro_memory_descriptor {
                flags: flags(d.flags),
                ptr,
                offset: d.offset,
                start: d.start,
                select: d.select,
                disconnect: d.disconnect,
                len: d.len,
                addrspace,
            });
        }
        Some(Self {
            map,
            _names: names,
            descriptors,
        })
    }

    pub fn layout(&self) -> &retroflux_sdk::MemoryLayout {
        self.map.layout()
    }

    pub fn register(&self, environment: sys::retro_environment_t) {
        let Some(env) = environment else {
            return;
        };
        if !self.descriptors.is_empty() {
            // RetroArch 69a4f0e cheat_manager.c scans [ptr, ptr + len),
            // unlike rcheevos, which applies offset. Warn once, don't rebase.
            if self
                .map
                .layout()
                .descriptors
                .iter()
                .any(|d| d.flags.system_ram && d.offset != 0)
            {
                let mut logger = sys::retro_log_callback { log: None };
                // SAFETY: synchronous output struct and a static format with no arguments.
                unsafe {
                    if env(
                        sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
                        ptr::from_mut(&mut logger).cast(),
                    ) && let Some(log) = logger.log
                    {
                        log(
                            sys::RETRO_LOG_WARN,
                            c"RetroArch cheat search ignores SYSTEM_RAM offsets; use zero-offset buffers.\n".as_ptr(),
                        );
                    }
                }
            }
            let mut map = sys::retro_memory_map {
                descriptors: self.descriptors.as_ptr(),
                // Count checked at native load.
                num_descriptors: self.descriptors.len() as u32,
            };
            // SAFETY: synchronous input struct; descriptors and pointees outlive the call.
            unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_MEMORY_MAPS,
                    ptr::from_mut(&mut map).cast(),
                );
            }
        }
        if let Some(mut enabled) = self.map.layout().achievements {
            // SAFETY: this optional command reads a single bool during the call.
            unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_SUPPORT_ACHIEVEMENTS,
                    ptr::from_mut(&mut enabled).cast(),
                );
            }
        }
    }
}

fn flags(f: MemoryFlags) -> u64 {
    let mut bits = 0;
    for (set, bit) in [
        (f.constant, sys::RETRO_MEMDESC_CONST),
        (f.big_endian, sys::RETRO_MEMDESC_BIGENDIAN),
        (f.system_ram, sys::RETRO_MEMDESC_SYSTEM_RAM),
        (f.save_ram, sys::RETRO_MEMDESC_SAVE_RAM),
        (f.video_ram, sys::RETRO_MEMDESC_VIDEO_RAM),
    ] {
        if set {
            bits |= bit;
        }
    }
    bits |= match f.alignment {
        MemoryWidth::Byte => 0,
        MemoryWidth::Two => sys::RETRO_MEMDESC_ALIGN_2,
        MemoryWidth::Four => sys::RETRO_MEMDESC_ALIGN_4,
        MemoryWidth::Eight => sys::RETRO_MEMDESC_ALIGN_8,
    };
    bits |= match f.minimum_size {
        MemoryWidth::Byte => 0,
        MemoryWidth::Two => sys::RETRO_MEMDESC_MINSIZE_2,
        MemoryWidth::Four => sys::RETRO_MEMDESC_MINSIZE_4,
        MemoryWidth::Eight => sys::RETRO_MEMDESC_MINSIZE_8,
    };
    bits.into()
}
