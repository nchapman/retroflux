//! Startup options through the generated libretro entry points.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Step,
};

struct Display(u32);

impl Emulator for Display {
    const INFO: CoreInfo = CoreInfo {
        name: "Display",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const OPTIONS: &'static [CoreOption] = &[
        CoreOption::new("width", "Width", "2", &["4", "2"]).startup_only(),
        CoreOption::new("brightness", "Brightness", "2", &["4", "2"]),
        CoreOption::new("contrast", "Contrast", "2", &["4", "2"]),
    ];

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(
            config.option("width").ok_or("missing width")?.parse()?,
        ))
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: self.0,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn set_options(&mut self, updates: &[retroflux_sdk::OptionUpdate]) -> Result<(), CoreError> {
        if REJECT.get() {
            return Err("rejected live update".into());
        }
        let [brightness, contrast] = updates else {
            return Err("expected both live values together, without width".into());
        };
        assert_eq!((brightness.key, contrast.key), ("brightness", "contrast"));
        let changed = BATCHES.get() == 0;
        for update in updates {
            assert_eq!(update.changed(), changed);
            assert_eq!(update.value, if self.0 == 4 { "2" } else { "4" });
        }
        BATCHES.set(BATCHES.get() + 1);
        Ok(())
    }
    fn save_ram_bytes(&self) -> usize {
        self.0 as usize
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        STEPS.set(STEPS.get() + 1);
        Ok(Step::Continue)
    }
}

export_core!(Display, Xrgb1555);

// SAFETY: these declarations link to the generated, signature-checked exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static END: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static REJECT: Cell<bool> = const { Cell::new(false) };
    static BATCHES: Cell<u32> = const { Cell::new(0) };
    static STEPS: Cell<u32> = const { Cell::new(0) };
    static RESPONSE: Cell<(bool, Option<&'static CStr>)> = const { Cell::new((false, None)) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    if matches!(
        cmd,
        sys::RETROFLUX_ENVIRONMENT_STEP_FAILED | sys::RETRO_ENVIRONMENT_SHUTDOWN
    ) {
        END.with_borrow_mut(|events| events.push(cmd));
        return true;
    }
    if cmd == sys::RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE {
        // SAFETY: the frontend receives a writable update flag.
        unsafe { *data.cast::<bool>() = true };
        return true;
    }
    if cmd == sys::RETRO_ENVIRONMENT_GET_VARIABLE {
        let (supported, value) = RESPONSE.get();
        // SAFETY: GET_VARIABLE provides a writable variable; strings are static.
        unsafe {
            (*data.cast::<sys::retro_variable>()).value = value.map_or(ptr::null(), CStr::as_ptr)
        };
        return supported;
    }
    cmd == sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME || cmd == sys::RETRO_ENVIRONMENT_SET_VARIABLES
}

#[test]
fn live_notifications_are_batched_without_reapplying_startup_geometry() {
    extern "C" fn poll() {}
    // SAFETY: sole owner, static callback, no content and a live AV output.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        for (supported, value, width) in [
            (true, Some(c"4"), 4),
            (false, Some(c"4"), 2),
            (true, None, 2),
            (true, Some(c"removed"), 2),
            (true, Some(c"\xff"), 2),
        ] {
            RESPONSE.set((supported, value));
            assert!(retro_load_game(ptr::null()));
            let mut av = std::mem::zeroed::<sys::retro_system_av_info>();
            retro_get_system_av_info(&mut av);
            assert_eq!(av.geometry.base_width, width);
            assert_eq!(
                retro_get_memory_size(sys::RETRO_MEMORY_SAVE_RAM),
                width as usize
            );
            // A frontend can re-send every selection on a live update.
            RESPONSE.set((true, Some(if width == 4 { c"2" } else { c"4" })));
            STEPS.set(0);
            BATCHES.set(0);
            retro_run();
            retro_run();
            assert_eq!(BATCHES.get(), 2);
            assert_eq!(STEPS.get(), 2);
            retro_get_system_av_info(&mut av);
            assert_eq!(av.geometry.base_width, width);
            retro_unload_game();
        }
        // A rejected live update fails the step before run_frame.
        RESPONSE.set((true, Some(c"2")));
        assert!(retro_load_game(ptr::null()));
        STEPS.set(0);
        REJECT.set(true);
        retro_run();
        retro_run();
        retro_unload_game();
        retro_deinit();
        assert_eq!(STEPS.get(), 0);
        assert_eq!(
            END.take(),
            [
                sys::RETROFLUX_ENVIRONMENT_STEP_FAILED,
                sys::RETRO_ENVIRONMENT_SHUTDOWN
            ]
        );
    }
}
