use std::ffi::{CStr, c_char};
use std::sync::atomic::Ordering::Relaxed;

use retroflux_sdk::{Emulator, NativeSession};

use super::{Export, Operation};

impl<E: Emulator> Export<E> {
    pub fn cheat_reset(&self) {
        self.update_cheats(|session| {
            let _ = session.clear_cheats();
        });
    }

    /// # Safety
    /// Non-null `code` must be a readable, immutable NUL-terminated string
    /// disjoint from core storage for the duration of the call.
    pub unsafe fn cheat_set(&self, index: u32, enabled: bool, code: *const c_char) {
        self.update_cheats(|session| {
            if code.is_null() {
                return;
            }
            // SAFETY: non-null and valid per the caller's contract.
            if let Ok(code) = unsafe { CStr::from_ptr(code) }.to_str() {
                let _ = session.set_cheat(index, enabled, code);
            }
        });
    }

    fn update_cheats(&self, apply: impl FnOnce(&mut NativeSession<E>)) {
        self.call(Operation::Active, |state| {
            let Some(machine) = &mut state.machine else {
                return;
            };
            if machine.session.is_shutdown() {
                return;
            }
            // Neither libretro entry point can report an ordinary rejection.
            apply(&mut machine.session);
            if machine.session.is_failed() {
                self.failed.store(true, Relaxed);
            }
        });
    }
}
