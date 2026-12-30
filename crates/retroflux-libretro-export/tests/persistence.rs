//! Optional SDK capabilities through the generated C entry points.
#![allow(unsafe_code)]

use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::Mutex;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Step,
};

struct Counter {
    value: [u8; 2],
    increment: u16,
}

impl Emulator for Counter {
    const INFO: CoreInfo = CoreInfo {
        name: "Counter",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const SAVE_RAM_BYTES: usize = 2;
    const STATE_BYTES: usize = 2;
    const ATOMIC_RESTORE: bool = true;
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "counter_step",
        "Increment",
        "1",
        &["2", "1", "3"],
    )];

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let mut machine = Self {
            value: [0; 2],
            increment: 0,
        };
        for &(key, value) in config.options() {
            machine.set_option(key, value)?;
        }
        Ok(machine)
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

    fn system_ram(&self) -> &[u8] {
        if SHORT_VIEW.get() {
            return &self.value[..1];
        }
        &self.value
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        if self.value == [253; 2] {
            return Err("reset step failed".into());
        }
        self.value = [0; 2];
        Ok(())
    }

    fn set_option(&mut self, _: &str, value: &str) -> Result<(), CoreError> {
        if REJECT_OPTION.get() {
            return Err("probe option failure".into());
        }
        self.increment = value.parse()?;
        Ok(())
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&self.value);
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes == [254; 2] {
            return Err("wrong game".into());
        }
        self.value.copy_from_slice(bytes);
        assert_ne!(self.value, [255; 2], "probe state panic");
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let value = u16::from_le_bytes(self.value) + self.increment;
        self.value = value.to_le_bytes();
        let ram = frame.save_ram();
        ram[1].set(ram[0].get() + value as u8);
        Ok(if value == 8 {
            Step::Shutdown
        } else {
            Step::Continue
        })
    }
}

export_core!(Counter, Xrgb1555);

// SAFETY: these declarations link to the generated, signature-checked exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, len: usize) -> bool;
    fn retro_unserialize(data: *const c_void, len: usize) -> bool;
    fn retro_run();
    fn retro_reset();
    fn retro_unload_game();
    fn retro_deinit();
}

static SERIAL: Mutex<()> = Mutex::new(());

thread_local! {
    static MODERN: Cell<usize> = const { Cell::new(0) };
    static TABLE: Cell<*const sys::retro_variable> = const { Cell::new(ptr::null()) };
    static CHOICE: Cell<Option<&'static CStr>> = const { Cell::new(Some(c"2")) };
    static SUPPORTED: Cell<bool> = const { Cell::new(true) };
    static SHORT_VIEW: Cell<bool> = const { Cell::new(false) };
    static REJECT_OPTION: Cell<bool> = const { Cell::new(false) };
    static UPDATED: Cell<bool> = const { Cell::new(false) };
    static SHUTDOWN: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: each command receives its corresponding typed ABI payload.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => return true,
            sys::RETRO_ENVIRONMENT_SET_VARIABLES => TABLE.set(data.cast()),
            sys::RETRO_ENVIRONMENT_GET_VARIABLE => {
                let query = &mut *data.cast::<sys::retro_variable>();
                if CStr::from_ptr(query.key) == c"counter_step" {
                    query.value = CHOICE.get().map_or(ptr::null(), CStr::as_ptr);
                    return SUPPORTED.get();
                }
            }
            sys::RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE => {
                *data.cast::<bool>() = UPDATED.replace(false)
            }
            sys::RETRO_ENVIRONMENT_SHUTDOWN => SHUTDOWN.set(true),
            _ => return false,
        }
    }
    true
}

extern "C" fn poll() {}

#[test]
fn a_shortened_ram_view_cannot_expose_less_than_the_reported_size() {
    let _guard = SERIAL.lock().unwrap();
    const SYSTEM: u32 = sys::RETRO_MEMORY_SYSTEM_RAM;
    // SAFETY: sole owner and static callback. Never dereference a short view.
    unsafe {
        retro_set_environment(Some(environment));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        assert_eq!(retro_get_memory_size(SYSTEM), 2);
        assert!(!retro_get_memory_data(SYSTEM).is_null());
        SHORT_VIEW.set(true);
        assert_eq!(retro_get_memory_size(SYSTEM), 2);
        assert!(retro_get_memory_data(SYSTEM).is_null());
        SHORT_VIEW.set(false);
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn observation_queries_follow_machine_state_but_cannot_change_it() {
    let _guard = SERIAL.lock().unwrap();
    const SYSTEM: u32 = sys::RETRO_MEMORY_SYSTEM_RAM;
    const VIDEO: u32 = sys::RETRO_MEMORY_VIDEO_RAM;
    // SAFETY: sole owner, static callbacks, disjoint state input. Reacquire
    // each two-byte observation and access it only until the next call.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        assert_eq!(retro_get_memory_size(SYSTEM), 0);
        assert!(retro_get_memory_data(SYSTEM).is_null());
        assert!(retro_load_game(ptr::null()));
        assert_eq!(retro_get_memory_size(VIDEO), 0);
        assert!(retro_get_memory_data(VIDEO).is_null());
        let snapshot = || {
            assert_eq!(retro_get_memory_size(SYSTEM), 2);
            let data = retro_get_memory_data(SYSTEM).cast::<[u8; 2]>();
            assert!(!data.is_null());
            data
        };
        assert_eq!(*snapshot(), [0, 0]);
        retro_run();
        assert_eq!(*snapshot(), [2, 0]);
        *snapshot() = [99, 0];
        assert_eq!(*snapshot(), [2, 0]);
        retro_reset();
        assert_eq!(*snapshot(), [0, 0]);
        assert!(retro_unserialize([6_u8, 0].as_ptr().cast(), 2));
        assert_eq!(*snapshot(), [6, 0]);
        retro_run();
        assert!(SHUTDOWN.get());
        assert_eq!(*snapshot(), [8, 0]);
        retro_unload_game();
        assert_eq!(retro_get_memory_size(SYSTEM), 0);
        assert!(retro_get_memory_data(SYSTEM).is_null());
        assert!(retro_load_game(ptr::null()));
        assert_eq!(*snapshot(), [0, 0]);
        retro_deinit();
    }
}

#[test]
fn options_battery_and_states_follow_the_loaded_session() {
    let _guard = SERIAL.lock().unwrap();
    const RAM: u32 = sys::RETRO_MEMORY_SAVE_RAM;
    // Offset the state buffer by one byte to exercise unaligned access.
    let mut storage = [0xaaaa_u16; 2];
    // SAFETY: sole owner, static callbacks, separate state storage. RAM and
    // option pointers are inspected only between calls while live.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        let table = TABLE.get();
        assert!(!table.is_null());
        assert_eq!(CStr::from_ptr((*table).key), c"counter_step");
        assert_eq!(CStr::from_ptr((*table).value), c"Increment; 1|2|3");
        assert!((*table.add(1)).key.is_null() && (*table.add(1)).value.is_null());
        assert_eq!(retro_serialize_size(), 0);
        assert!(retro_get_memory_data(RAM).is_null());
        assert!(retro_load_game(ptr::null()));
        assert_eq!(retro_get_memory_size(RAM), 2);
        assert_eq!(retro_get_memory_size(1), 0);
        assert!(retro_get_memory_data(1).is_null());
        let ram = retro_get_memory_data(RAM).cast::<u8>();
        assert!(!ram.is_null());
        *ram = 10;
        retro_run();
        assert_eq!(*ram.add(1), 12);

        let bytes = storage.as_mut_ptr().cast::<u8>().add(1);
        assert_eq!(retro_serialize_size(), 2);
        assert!(!retro_serialize(ptr::null_mut(), 2));
        assert!(!retro_unserialize(ptr::null(), 2));
        for len in [0, 1] {
            assert!(!retro_serialize(bytes.cast(), len));
            assert!(!retro_unserialize(bytes.cast(), len));
        }
        // A frontend may reuse a larger allocation. Only the reported
        // state prefix belongs to the serializer, not the trailing byte.
        assert!(retro_serialize(bytes.cast(), 3));
        assert!(!retro_unserialize(bytes.cast(), 3));
        assert_eq!(bytes.sub(1).cast::<[u8; 4]>().read(), [0xaa, 2, 0, 0xaa]);
        assert!(!retro_unserialize([254_u8; 2].as_ptr().cast(), 2));
        assert!(!SHUTDOWN.get());
        assert_eq!(retro_get_memory_data(RAM), ram.cast());
        assert!(retro_serialize(bytes.cast(), 2));
        assert_eq!(bytes.cast::<[u8; 2]>().read(), [2, 0]);
        CHOICE.set(Some(c"3"));
        retro_run();
        assert_eq!(*ram.add(1), 14); // No update signalled yet.
        UPDATED.set(true);
        retro_run();
        assert_eq!(*ram.add(1), 17);
        *ram = 20;
        assert!(retro_unserialize(bytes.cast(), 2));
        assert_eq!(retro_get_memory_data(RAM), ram.cast());
        retro_run();
        assert_eq!(*ram.add(1), 25); // Restored counter, current RAM and option.
        retro_run();
        assert!(SHUTDOWN.get());
        retro_run(); // Even a late run must leave the final snapshot readable.
        assert_eq!(retro_get_memory_size(RAM), 2);
        assert_eq!(retro_get_memory_data(RAM), ram.cast());
        assert_eq!(*ram.add(1), 28);
        assert!(retro_serialize(bytes.cast(), 2));
        assert_eq!(bytes.cast::<[u8; 2]>().read(), [8, 0]);
        retro_unload_game();
        assert_eq!(retro_get_memory_size(RAM), 0);
        assert_eq!(retro_serialize_size(), 0);
        assert!(!retro_serialize(bytes.cast(), 2));
        assert!(!retro_unserialize(bytes.cast(), 2));

        retro_deinit();
        SHUTDOWN.set(false);
        retro_set_environment(Some(environment));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        assert!(!SHUTDOWN.get());
        assert!(!retro_unserialize([255_u8; 2].as_ptr().cast(), 2));
        assert!(SHUTDOWN.get());
        assert!(retro_get_memory_data(RAM).is_null());
        assert_eq!(retro_serialize_size(), 0);
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn stale_startup_choices_use_the_declared_default() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: sole owner, static callbacks, RAM inspected only while loaded.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        for stale in [c"removed", c"\xff"] {
            CHOICE.set(Some(stale));
            assert!(retro_load_game(ptr::null()));
            retro_run();
            let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
            assert!(!ram.is_null());
            assert_eq!(*ram.add(1), 1);
            assert!(!SHUTDOWN.get());
            retro_unload_game();
        }
        retro_deinit();
    }
}

#[test]
fn stale_live_choices_restore_the_default_and_allow_later_updates() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: sole owner, static callbacks, RAM inspected only while loaded.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        for stale in [c"removed", c"\xff"] {
            CHOICE.set(Some(c"2"));
            assert!(retro_load_game(ptr::null()));
            for (choice, expected) in [(stale, 1), (c"3", 4)] {
                CHOICE.set(Some(choice));
                UPDATED.set(true);
                retro_run();
                assert!(!SHUTDOWN.get());
                let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
                assert!(!ram.is_null());
                assert_eq!(*ram.add(1), expected);
            }
            retro_unload_game();
        }
        retro_deinit();
    }
}

#[test]
fn failed_reset_requests_shutdown_despite_the_void_abi() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: sole owner, live input buffer, and static callbacks.
    unsafe {
        retro_set_environment(Some(environment));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        let state = [253u8; 2];
        assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
        retro_reset();
        assert!(SHUTDOWN.get());
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn missing_queries_keep_the_selection_but_hook_errors_stop_the_session() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: sole owner, static callbacks, RAM inspected only while loaded.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        for (supported, choice, expected) in [(false, Some(c"3"), 2), (true, None, 4)] {
            SUPPORTED.set(supported);
            CHOICE.set(choice);
            UPDATED.set(true);
            retro_run();
            let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
            assert!(!ram.is_null());
            assert_eq!(*ram.add(1), expected);
        }
        REJECT_OPTION.set(true);
        CHOICE.set(Some(c"removed"));
        UPDATED.set(true);
        retro_run();
        assert!(SHUTDOWN.get());
        retro_unload_game();
        retro_deinit();
    }
}

unsafe extern "C" fn modern_environment(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: GET_CORE_OPTIONS_VERSION supplies an unsigned output. All
    // other payloads are forwarded unchanged to the regular frontend.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION => *data.cast::<u32>() = 2,
            sys::RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2 => {
                MODERN.set(MODERN.get() + 1);
                return false; // Categories unsupported, options still registered.
            }
            _ => return environment(cmd, data),
        }
    }
    true
}

#[test]
fn modern_options_skip_legacy_submission_but_keep_queries_and_updates() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: sole owner, static callbacks, RAM inspected only while loaded.
    unsafe {
        retro_set_environment(Some(modern_environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        assert!(!ram.is_null());
        retro_run();
        assert_eq!(*ram.add(1), 2);
        CHOICE.set(Some(c"3"));
        UPDATED.set(true);
        retro_run();
        assert_eq!(*ram.add(1), 5);
        assert_eq!(MODERN.get(), 1);
        assert!(TABLE.get().is_null());
        retro_unload_game();
        retro_deinit();
    }
}
