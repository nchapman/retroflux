use std::ffi::{CStr, CString, c_char};
use std::ptr;

use retroflux_sdk::{Emulator, NativeSession, Subsystem, SubsystemInput};

use super::{Callbacks, Load};
use crate::sys;

// RetroArch 69a4f0ea runloop.c shallow-copies the outer array. Retain the
// nested allocations and C strings across environment probes until deinit.
#[derive(Default)]
pub(super) struct Table {
    names: Vec<CString>,
    memory: Vec<Vec<sys::retro_subsystem_memory_info>>,
    slots: Vec<Vec<sys::retro_subsystem_rom_info>>,
    modes: Vec<sys::retro_subsystem_info>,
}

impl Table {
    fn text(&mut self, value: &str) -> *const c_char {
        let name = CString::new(value).expect("validated subsystem string");
        let ptr = name.as_ptr();
        self.names.push(name);
        ptr
    }

    fn build(&mut self, modes: &[Subsystem]) {
        for mode in modes {
            let mut slots = Vec::new();
            for slot in mode.slots {
                let memory: Vec<_> = slot
                    .memory
                    .iter()
                    .map(|region| sys::retro_subsystem_memory_info {
                        extension: self.text(region.extension),
                        type_: region.id,
                    })
                    .collect();
                slots.push(sys::retro_subsystem_rom_info {
                    desc: self.text(slot.description),
                    valid_extensions: self.text(&slot.extensions.join("|")),
                    need_fullpath: slot.need_fullpath,
                    block_extract: slot.block_extract,
                    required: slot.required,
                    memory: if memory.is_empty() {
                        ptr::null()
                    } else {
                        memory.as_ptr()
                    },
                    num_memory: memory.len() as u32,
                });
                self.memory.push(memory);
            }
            let desc = self.text(mode.description);
            let ident = self.text(mode.ident);
            self.modes.push(sys::retro_subsystem_info {
                desc,
                ident,
                roms: slots.as_ptr(),
                num_roms: slots.len() as u32,
                id: mode.id,
            });
            self.slots.push(slots);
        }
        // SAFETY: the ABI sentinel contains only null pointers and unsigned zeros.
        self.modes.push(unsafe { std::mem::zeroed() });
    }

    pub(super) fn register(&mut self, callbacks: &Callbacks, modes: &[Subsystem]) {
        let Some(env) = callbacks.environment else {
            return;
        };
        if modes.is_empty() {
            return;
        }
        if let Err(error) = Subsystem::validate_all(modes) {
            callbacks.report(&error.to_string());
            return;
        }
        if self.modes.is_empty() {
            self.build(modes);
        }
        // SAFETY: terminated, immutable table with owned nested allocations.
        unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO,
                self.modes.as_ptr().cast_mut().cast(),
            )
        };
    }
}

/// # Safety
/// For a matching mode and count, non-null info points to `count` aligned
/// entries. Paths are live C strings. Non-null byte buffers of supported
/// length are immutable single allocations readable for `'a` (the load call).
pub(super) unsafe fn decode<'a, E: Emulator>(
    id: u32,
    info: *const sys::retro_game_info,
    count: usize,
) -> Option<Load<'a>> {
    Subsystem::validate_all(E::SUBSYSTEMS).ok()?;
    let mode = E::SUBSYSTEMS.iter().find(|mode| mode.id == id)?;
    if count != mode.slots.len() || info.is_null() {
        return None;
    }
    // SAFETY: checked bounded count and non-null; caller supplies the array.
    let entries = unsafe { std::slice::from_raw_parts(info, count) };
    let mut inputs = Vec::with_capacity(count);
    for (slot, game) in mode.slots.iter().zip(entries) {
        let input = if game.path.is_null()
            && game.data.is_null()
            && game.size == 0
            && game.meta.is_null()
        {
            if slot.required {
                return None;
            }
            SubsystemInput::Missing
        } else if slot.need_fullpath {
            if game.path.is_null() {
                return None;
            }
            // SAFETY: copy the supplied C string before any environment call.
            let path = unsafe { CStr::from_ptr(game.path) }.to_str().ok()?;
            SubsystemInput::Path(path.into())
        } else {
            if game.data.is_null() || game.size > isize::MAX as usize {
                return None;
            }
            // SAFETY: checked null and size, caller guarantees a live allocation.
            SubsystemInput::Bytes(unsafe {
                std::slice::from_raw_parts(game.data.cast(), game.size)
            })
        };
        inputs.push(input);
    }
    Some(Load::Subsystem(id, inputs))
}

pub(super) fn memory<E: Emulator>(session: &NativeSession<E>, id: u32) -> &[std::cell::Cell<u8>] {
    session
        .subsystem_memory()
        .find_map(|(key, bytes)| (key == id).then_some(bytes))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::ffi::c_void;

    use super::*;

    #[test]
    fn invalid_table_requests_diagnostics_instead_of_registering() {
        thread_local! {
            static COMMANDS: Cell<Vec<u32>> = const { Cell::new(Vec::new()) };
        }
        unsafe extern "C" fn environment(cmd: u32, _: *mut c_void) -> bool {
            let mut commands = COMMANDS.take();
            commands.push(cmd);
            COMMANDS.set(commands);
            false
        }
        let invalid = Subsystem {
            id: 5,
            ident: "pair",
            description: "Pair",
            slots: &[],
        };
        let mut callbacks = Callbacks::default();
        callbacks.environment = Some(environment);
        Table::default().register(&callbacks, &[invalid]);
        assert_eq!(COMMANDS.take(), [sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE]);
    }
}
