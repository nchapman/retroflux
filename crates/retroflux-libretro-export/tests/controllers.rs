//! Controller choices through the generated libretro entry points.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Button, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry,
    InputDescriptor, Step,
};

struct Pads;

impl Emulator for Pads {
    const INFO: CoreInfo = CoreInfo {
        name: "Pads",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &[
        InputDescriptor {
            port: 1,
            control: Button::R3.control(),
            description: "Boost",
        },
        InputDescriptor {
            port: 0,
            control: Button::B.control(),
            description: "Jump",
        },
        InputDescriptor {
            port: 1,
            control: Button::B.control(),
            description: "Jump",
        },
    ];

    fn load(_: Content<'_>) -> Result<Self, CoreError> {
        Ok(Self)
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
    fn reset(&mut self) {}
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let buttons = frame.joypad(1).0;
        LOG.with_borrow_mut(|log| log.buttons.push(buttons));
        Ok(Step::Continue)
    }
}

export_core!(Pads, Xrgb1555);

// SAFETY: these declarations link to the generated, signature-checked exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_input_state(cb: sys::retro_input_state_t);
    fn retro_set_controller_port_device(port: u32, device: u32);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

#[derive(Default)]
struct Log {
    descriptors: usize,
    tables: Vec<Vec<(u32, Vec<u8>)>>,
    buttons: Vec<u16>,
}
thread_local! { static LOG: RefCell<Log> = RefCell::default(); }

unsafe extern "C" fn environment<const ACCEPT: bool>(cmd: u32, data: *mut c_void) -> bool {
    match cmd {
        sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => true,
        sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => {
            LOG.with_borrow_mut(|log| log.descriptors += 1);
            ACCEPT
        }
        sys::RETRO_ENVIRONMENT_SET_CONTROLLER_INFO => {
            let mut ports = Vec::new();
            let table = data.cast::<sys::retro_controller_info>();
            if table.is_null() {
                return false;
            }
            for i in 0..=2 {
                // SAFETY: the fixture declares two ports followed by a sentinel.
                let port = unsafe { *table.add(i) };
                if port.types.is_null() && port.num_types == 0 {
                    LOG.with_borrow_mut(|log| log.tables.push(ports));
                    break;
                }
                if port.types.is_null() || port.num_types != 1 {
                    return false;
                }
                // SAFETY: this port provides one choice with a C string label.
                unsafe {
                    let choice = *port.types;
                    if choice.desc.is_null() {
                        return false;
                    }
                    ports.push((choice.id, CStr::from_ptr(choice.desc).to_bytes().to_vec()));
                }
            }
            ACCEPT
        }
        _ => false,
    }
}

extern "C" fn poll() {}
extern "C" fn input(port: u32, device: u32, index: u32, id: u32) -> i16 {
    i16::from((port, device, index, id) == (1, sys::RETRO_DEVICE_JOYPAD, 0, Button::R3 as u32))
}

#[test]
fn controllers_are_optional_and_advertised_once_per_load_not_per_button() {
    // SAFETY: sole owner, static callbacks and no content.
    unsafe {
        retro_set_environment(Some(environment::<false>));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        assert!(!retro_load_game(ptr::null()));
        retro_init();
        LOG.with_borrow(|log| assert!(log.tables.is_empty()));
        assert!(retro_load_game(ptr::null()));
        assert!(!retro_load_game(ptr::null()));
        retro_run();
        retro_unload_game();
        retro_set_environment(Some(environment::<true>));
        LOG.with_borrow(|log| assert_eq!(log.tables.len(), 1));
        retro_set_controller_port_device(1, sys::RETRO_DEVICE_NONE);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        retro_set_controller_port_device(1, sys::RETRO_DEVICE_JOYPAD);
        retro_run();
        retro_unload_game();
        // Reload with the same environment, then without an environment at all.
        assert!(retro_load_game(ptr::null()));
        retro_unload_game();
        retro_set_environment(None);
        let game = sys::retro_game_info {
            path: ptr::null(),
            data: ptr::null(),
            size: 0,
            meta: ptr::null(),
        };
        assert!(retro_load_game(&game));
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(log.descriptors, 2);
    let ports = vec![(sys::RETRO_DEVICE_JOYPAD, b"RetroPad".to_vec()); 2];
    assert_eq!(log.tables, vec![ports; 3]);
    assert_eq!(log.buttons, [0x8000, 0, 0x8000, 0x8000]);
}
