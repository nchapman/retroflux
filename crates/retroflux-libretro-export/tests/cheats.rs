//! Indexed cheats through the generated libretro symbols.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Cheats, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig, LoadContent,
    Step,
};

#[derive(Debug, PartialEq)]
enum Event {
    Set(u32, bool, String),
    Clear,
    Frame(Vec<String>),
    Shutdown,
}

thread_local! { static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) }; }

fn record(event: Event) {
    EVENTS.with_borrow_mut(|events| events.push(event));
}

struct Machine {
    width: u32,
    supported: bool,
    enabled: BTreeMap<u32, String>,
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "codes",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            width: 1,
            supported: matches!(content, LoadContent::None),
            enabled: BTreeMap::new(),
        })
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: self.width,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        panic!("unexpected machine reset")
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        record(Event::Frame(self.enabled.values().cloned().collect()));
        Ok(Step::Shutdown)
    }
    fn cheats(&mut self) -> Option<&mut dyn Cheats> {
        self.supported.then_some(self)
    }
}

impl Cheats for Machine {
    fn set(&mut self, index: u32, enabled: bool, code: &str) -> Result<(), CoreError> {
        record(Event::Set(index, enabled, code.into()));
        match code {
            "reject" => return Err("bad code".into()),
            "resize" => self.width = 2,
            "panic" => panic!("broken hook"),
            _ if enabled => {
                self.enabled.insert(index, code.into());
            }
            _ => {
                self.enabled.remove(&index);
            }
        }
        Ok(())
    }
    fn clear(&mut self) {
        self.enabled.clear();
        record(Event::Clear);
    }
}

export_core!(Machine, Xrgb1555);

// SAFETY: these declarations link to the signature-checked exports above.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_cheat_set(index: u32, enabled: bool, code: *const c_char);
    fn retro_cheat_reset();
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

extern "C" fn poll() {}

extern "C" fn environment(cmd: u32, _: *mut c_void) -> bool {
    if cmd == sys::RETRO_ENVIRONMENT_SHUTDOWN {
        record(Event::Shutdown);
    }
    cmd == sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME
}

#[test]
fn cheat_calls_only_reach_a_live_machine_and_fatal_errors_request_shutdown() {
    use Event::*;
    // SAFETY: sole owner, static callback, no content and live C strings or null.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        retro_cheat_reset();
        retro_cheat_set(1, true, c"before".as_ptr());
        assert!(retro_load_game(ptr::null()));
        retro_cheat_set(3, true, ptr::null());
        retro_cheat_set(3, true, c"".as_ptr());
        retro_cheat_set(3, true, c"\xff".as_ptr());
        retro_cheat_set(u32::MAX, true, c" A+β ".as_ptr());
        retro_cheat_set(u32::MAX, false, c"replacement".as_ptr());
        retro_cheat_set(3, true, c"old".as_ptr());
        retro_cheat_reset();
        retro_cheat_set(0, true, c"replay".as_ptr());
        retro_cheat_set(0, true, c"reject".as_ptr());
        retro_run();
        retro_cheat_reset();
        retro_cheat_set(0, true, c"after".as_ptr());
        retro_unload_game();
        retro_cheat_reset();
        retro_deinit();
        assert_eq!(
            EVENTS.take(),
            [
                Set(u32::MAX, true, " A+β ".into()),
                Set(u32::MAX, false, "replacement".into()),
                Set(3, true, "old".into()),
                Clear,
                Set(0, true, "replay".into()),
                Set(0, true, "reject".into()),
                Frame(vec!["replay".into()]),
                Shutdown,
            ]
        );

        // Byte loads do not offer cheats. Both ABI calls must be harmless.
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_init();
        let game = sys::retro_game_info {
            path: ptr::null(),
            data: b"x".as_ptr().cast(),
            size: 1,
            meta: ptr::null(),
        };
        assert!(retro_load_game(&game));
        retro_cheat_set(0, true, c"panic".as_ptr());
        retro_cheat_reset();
        retro_run();
        retro_unload_game();
        retro_deinit();
        assert_eq!(EVENTS.take(), [Frame(vec![]), Shutdown]);

        for code in [c"resize", c"panic"] {
            retro_set_environment(Some(environment));
            retro_init();
            assert!(retro_load_game(ptr::null()));
            retro_cheat_set(0, true, code.as_ptr());
            retro_cheat_reset();
            retro_run();
            retro_unload_game();
            retro_deinit();
            assert_eq!(
                EVENTS.take(),
                [Set(0, true, code.to_str().unwrap().into()), Shutdown]
            );
        }
    }
}
