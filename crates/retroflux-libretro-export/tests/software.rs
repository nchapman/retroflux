//! Software port behavior through the generated C ABI.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::Mutex;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Control, CoreError, CoreInfo, Device, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Pixels, Region, Step,
};

struct Port {
    wide: bool,
    size: usize,
}

impl Emulator for Port {
    const INFO: CoreInfo = CoreInfo {
        name: "Software",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const RTC_BYTES: usize = 1;
    const SAVE_RAM_BYTES: usize = 1;

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            wide: false,
            size: match content {
                LoadContent::Path(_) => unreachable!(),
                LoadContent::None => 1,
                LoadContent::Bytes(bytes) => bytes.len(),
            },
        })
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        bytes.fill(0xff);
    }

    fn init_rtc(&self, bytes: &mut [u8]) {
        bytes[0] = self.size as u8;
    }

    fn region(&self) -> Region {
        Region::Pal
    }
    fn state_bytes(&self) -> usize {
        self.size
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.fill(42);
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        assert_eq!(bytes.len(), self.size);
        assert!(bytes.iter().all(|byte| *byte == 42));
        Ok(())
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: if self.wide { 2 } else { 1 },
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: if self.wide && !LOG.with_borrow(|log| log.fixed_rate) {
                50.
            } else {
                60.
            },
            sample_rate_hz: 44100.,
        }
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.rtc()[0].set(frame.rtc()[0].get() + 1);
        let pad = frame.joypad(2);
        LOG.with_borrow_mut(|log| log.pads.push(pad.0));
        let inputs = [
            Device::Analog,
            Device::Mouse,
            Device::Pointer,
            Device::LightGun,
            Device::Keyboard,
            Device::Joypad,
        ]
        .map(|device| {
            frame.input(
                2,
                Control {
                    device,
                    index: 1,
                    id: 7,
                },
            )
        });
        LOG.with_borrow_mut(|log| log.inputs.push(inputs));
        if !self.wide {
            self.wide = true;
            self.wide = frame.configure(self.av_info());
            if self.wide {
                assert!(frame.message("wide", 25));
                assert!(!frame.message("bad\0text", 1));
            }
        }
        let turns = LOG.with_borrow(|log| log.rotations.len() as u32);
        let accepted = frame.set_rotation(turns);
        assert_eq!(accepted, LOG.with_borrow(|log| log.accept));
        if !frame.repeat_frame() {
            if self.wide {
                frame.present(Pixels::Xrgb1555(&[[1, 2]]))?;
            } else {
                frame.present(Pixels::Xrgb1555(&[[1]]))?;
            }
        }
        Ok(Step::Continue)
    }
}

export_core!(Port, Xrgb1555);

// SAFETY: declarations link to the signature-checked generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_input_state(cb: sys::retro_input_state_t);
    fn retro_set_controller_port_device(port: u32, device: u32);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_get_region() -> u32;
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
thread_local! { static LOG: RefCell<Log> = RefCell::default(); }

#[derive(Default)]
struct Log {
    accept: bool,
    fixed_rate: bool,
    rotations: Vec<u32>,
    viewports: usize,
    probes: usize,
    pads: Vec<u16>,
    bitmasks: bool,
    mask_queries: usize,
    modes: Vec<(u32, f64)>,
    messages: Vec<(Vec<u8>, u32)>,
    video: Vec<(bool, u32, u32, usize)>,
    inputs: Vec<[i16; 6]>,
    shutdown: bool,
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    LOG.with_borrow_mut(|log| {
        // SAFETY: the exporter supplies the typed payload for each command.
        unsafe {
            match cmd {
                sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => return true,
                sys::RETRO_ENVIRONMENT_GET_INPUT_BITMASKS => return log.bitmasks,
                sys::RETRO_ENVIRONMENT_SET_ROTATION => {
                    log.rotations.push(data.cast::<u32>().read());
                    return log.accept;
                }
                sys::RETRO_ENVIRONMENT_SET_GEOMETRY => log.viewports += 1,
                sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
                    let info = &*data.cast::<sys::retro_system_av_info>();
                    log.modes.push((info.geometry.base_width, info.timing.fps));
                    return log.accept;
                }
                sys::RETRO_ENVIRONMENT_SET_MESSAGE => {
                    let message = &*data.cast::<sys::retro_message>();
                    log.messages.push((
                        CStr::from_ptr(message.msg).to_bytes().to_vec(),
                        message.frames,
                    ));
                }
                sys::RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                    log.probes += 1;
                    *data.cast::<bool>() = log.accept;
                }
                sys::RETRO_ENVIRONMENT_SHUTDOWN => log.shutdown = true,
                _ => return false,
            }
        }
        true
    })
}

extern "C" fn poll() {}
extern "C" fn input(port: u32, device: u32, index: u32, id: u32) -> i16 {
    if (port, device, index) == (2, sys::RETRO_DEVICE_JOYPAD, 0) {
        return match id {
            sys::RETRO_DEVICE_ID_JOYPAD_MASK => LOG.with_borrow_mut(|log| {
                log.mask_queries += 1;
                if log.bitmasks { 0x8100u16 as i16 } else { 0 }
            }),
            8 | 15 => 1,
            _ => 0,
        };
    }
    if (port, index, id) == (2, 1, 7) {
        -(device as i16)
    } else {
        0
    }
}
extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    LOG.with_borrow_mut(|log| log.video.push((data.is_null(), width, height, pitch)));
}

fn start() {
    LOG.set(Log::default());
    // SAFETY: SERIAL grants exclusive use and all callbacks are static.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_set_video_refresh(Some(video));
        retro_init();
        assert!(retro_load_game(ptr::null()));
    }
}

#[test]
fn increasing_maximum_width_requires_full_av_even_at_constant_timing() {
    let _guard = SERIAL.lock().unwrap();
    start();
    LOG.with_borrow_mut(|log| {
        log.fixed_rate = true;
        log.accept = true;
    });
    // SAFETY: the owner thread holds SERIAL for the loaded session.
    unsafe {
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert!(!log.shutdown);
    assert_eq!(log.viewports, 0);
    assert_eq!(log.modes, [(2, 60.)]);
    assert_eq!(log.video, [(false, 2, 1, 4)]);
}

#[test]
fn live_mode_rejection_acceptance_and_lazy_repeat() {
    let _guard = SERIAL.lock().unwrap();
    start();
    // SAFETY: owner-thread lifecycle and a writable numeric AV structure.
    unsafe {
        let mut av = std::mem::zeroed::<sys::retro_system_av_info>();
        retro_set_controller_port_device(2, sys::RETRO_DEVICE_NONE);
        retro_run();
        retro_get_system_av_info(&mut av);
        assert_eq!((av.geometry.base_width, av.timing.fps), (1, 60.));
        retro_set_controller_port_device(2, sys::RETRO_DEVICE_ANALOG);
        retro_run(); // Dupe unavailable: fall back to real pixels.
        LOG.with_borrow_mut(|log| log.accept = true);
        retro_run(); // New mode needs a real frame.
        retro_get_system_av_info(&mut av);
        assert_eq!(
            (av.geometry.base_width, av.geometry.max_width, av.timing.fps),
            (2, 2, 50.)
        );
        retro_run();
        retro_unload_game();
        LOG.with_borrow_mut(|log| log.accept = false);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert!(!log.shutdown);
    assert_eq!(log.pads, [0, 0x8100, 0x8100, 0x8100, 0x8100]);
    assert_eq!(log.mask_queries, 0);
    assert_eq!(log.inputs[0], [0; 6]);
    assert_eq!(log.inputs[1], [-5, -2, -6, -4, -3, -1]);
    assert_eq!(log.modes, [(2, 50.); 4]);
    assert_eq!(log.rotations, [0, 1, 2, 3, 0]);
    assert_eq!(log.messages, [(b"wide".to_vec(), 25)]);
    assert_eq!(log.probes, 2);
    assert_eq!(
        log.video,
        [
            (false, 1, 1, 2),
            (false, 1, 1, 2),
            (false, 2, 1, 4),
            (true, 2, 1, 4),
            (false, 1, 1, 2)
        ]
    );
}

#[test]
fn reset_and_restore_require_new_pixels_before_a_repeat() {
    let _guard = SERIAL.lock().unwrap();
    start();
    LOG.with_borrow_mut(|log| log.accept = true);
    // SAFETY: serialized lifecycle and a live buffer of the reported size.
    unsafe {
        retro_run();
        retro_run();
        let mut snapshot = vec![0u8; retro_serialize_size()];
        assert!(retro_serialize(
            snapshot.as_mut_ptr().cast(),
            snapshot.len()
        ));
        retro_reset();
        retro_run();
        retro_run();
        assert!(retro_unserialize(snapshot.as_ptr().cast(), snapshot.len()));
        retro_run();
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let repeats: Vec<_> = LOG.take().video.iter().map(|event| event.0).collect();
    assert_eq!(repeats, [false, true, false, true, false, true]);
}

#[test]
fn supported_joypad_masks_preserve_the_high_bit_in_one_query() {
    let _guard = SERIAL.lock().unwrap();
    start();
    LOG.with_borrow_mut(|log| log.bitmasks = true);
    // SAFETY: start installed static callbacks and loaded the test machine.
    unsafe {
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(log.mask_queries, 1);
    assert_eq!(log.pads, [0x8100]);
}

#[test]
fn reload_falls_back_to_buttons_when_masks_are_no_longer_supported() {
    let _guard = SERIAL.lock().unwrap();
    start();
    LOG.with_borrow_mut(|log| log.bitmasks = true);
    // SAFETY: serialized lifecycle, same static callbacks for both loads.
    unsafe {
        retro_run();
        retro_unload_game();
        LOG.with_borrow_mut(|log| log.bitmasks = false);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(log.pads, [0x8100, 0x8100]);
    assert_eq!(log.mask_queries, 1);
}

#[test]
fn power_on_defaults_are_visible_before_run_and_never_replace_restored_zeroes() {
    let _guard = SERIAL.lock().unwrap();
    start();
    // SAFETY: start loaded a machine with two one-byte regions. Access only
    // between synchronous calls, on the owner thread and before unload.
    unsafe {
        let ram = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        let rtc = retro_get_memory_data(sys::RETRO_MEMORY_RTC).cast::<u8>();
        assert!(!ram.is_null() && !rtc.is_null());
        assert_eq!((*ram, *rtc), (0xff, 1));
        *ram = 0;
        *rtc = 0;
        retro_run();
        assert_eq!((*ram, *rtc), (0, 1)); // One tick from the restored RTC.
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn rtc_region_and_content_dependent_state_follow_load_and_poison() {
    let _guard = SERIAL.lock().unwrap();
    start();
    const RTC: u32 = sys::RETRO_MEMORY_RTC;
    // SAFETY: owner-thread calls, separate state storage, and RTC accessed only
    // between calls before unload. The owner guard probe passes no pointers.
    unsafe {
        assert_eq!(retro_get_region(), sys::RETRO_REGION_PAL);
        assert_eq!(retro_get_memory_size(RTC), 1);
        let rtc = retro_get_memory_data(RTC).cast::<u8>();
        assert!(!rtc.is_null());
        assert_ne!(
            rtc.cast(),
            retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM)
        );
        *rtc = 10;
        retro_run();
        assert_eq!(*rtc, 11);
        assert_eq!(retro_serialize_size(), 1);
        retro_unload_game();
        assert_eq!(retro_get_region(), sys::RETRO_REGION_NTSC);
        assert!(retro_get_memory_data(RTC).is_null());
        let game = sys::retro_game_info {
            path: ptr::null(),
            data: b"rom".as_ptr().cast(),
            size: 3,
            meta: ptr::null(),
        };
        assert!(retro_load_game(&game));
        assert_eq!(retro_serialize_size(), 3);
        let mut state = [0u8; 3];
        assert!(retro_serialize(state.as_mut_ptr().cast(), 3));
        assert_eq!(state, [42; 3]);
        assert!(retro_unserialize(state.as_ptr().cast(), 3));
        assert_eq!(
            std::thread::spawn(|| retro_get_region()).join().unwrap(),
            sys::RETRO_REGION_NTSC
        );
        assert_eq!(retro_get_region(), sys::RETRO_REGION_NTSC);
        assert_eq!(retro_get_memory_size(RTC), 0);
        assert!(LOG.take().shutdown);
        retro_unload_game();
        retro_deinit();
    }
}
