//! Synchronous, owner-thread diagnostic fixture. One scenario per process.
mod abi;
mod capabilities;
mod hardware;
mod observe;
mod options;
mod subsystem;

use std::cell::{Cell, RefCell};
use std::env;
use std::ffi::{CStr, c_char, c_void};
use std::fs::OpenOptions;
use std::io::Write;
use std::ptr;

use abi::*;

// Public libretro.h memory block ID, independent of the frontend bindings.
const RETRO_MEMORY_RTC: u32 = 1;
const RETRO_MEMORY_SYSTEM_RAM: u32 = 2;
const RETRO_MEMORY_VIDEO_RAM: u32 = 3;
static VIDEO_RAM: [u8; 2] = [7, 8];

#[derive(Default)]
struct Core {
    scenario: String,
    observation: observe::Observation,
    render: hardware::Render,
    environment: Option<Environment>,
    system: *const c_char,
    save: *const c_char,
    frame: u32,
    firmware_color: u16,
    persistent: *const u8,
}

fn scenario() -> String {
    env::var("RETROFLUX_SCENARIO").unwrap_or_else(|_| "observe".into())
}

thread_local! {
    // Stable owner-thread storage, independent of Core borrows. Even the
    // oversized probe backs its entire advertised range with writable bytes.
    static SAVE_RAM: Vec<Cell<u8>> = {
        let mut ram = vec![Cell::new(0), Cell::new(10), Cell::new(20), Cell::new(255)];
        if scenario().starts_with("save-detect-") {
            ram.resize(128 * 1024, Cell::new(0xff));
        }
        if scenario().starts_with("save-genesis-") {
            ram.resize(64 * 1024 + 1, Cell::new(0xff));
        }
        if scenario() == "save-oversized" {
            ram.resize(16 * 1024 * 1024 + 1, Cell::new(0));
        }
        ram
    };
    static RTC: [Cell<u8>; 2] = const { [Cell::new(42), Cell::new(254)] };
    static CORE: RefCell<Core> = RefCell::new(Core {
        scenario: scenario(),
        ..Core::default()
    });
}

// Fail the isolated test process on fixture contract violations. Never unwind
// into a frontend, or let a failed assertion look like an expected load error.
fn with_core<T>(f: impl FnOnce(&mut Core) -> T + std::panic::UnwindSafe) -> T {
    std::panic::catch_unwind(|| CORE.with_borrow_mut(f)).unwrap_or_else(|_| std::process::abort())
}

fn trace(event: &str) {
    if let Some(path) = env::var_os("RETROFLUX_TRACE") {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        // Concurrent diff workers append to one trace. Keep each line in one write.
        file.write_all(format!("{event}\n").as_bytes()).unwrap();
    }
}

// A frontend may replace callbacks synchronously during SET_SYSTEM_AV_INFO.
// Keep these slots independent of the machine borrowed by retro_run.
macro_rules! setter {
    ($name:ident, $slot:ident, $ty:ty, $label:literal) => {
        thread_local! { static $slot: Cell<Option<$ty>> = const { Cell::new(None) }; }
        #[unsafe(no_mangle)]
        extern "C" fn $name(callback: $ty) {
            $slot.set(Some(callback));
            if observe::enabled(&scenario()) {
                trace(concat!("register callback=", $label));
            }
        }
    };
}
setter!(retro_set_video_refresh, VIDEO, Video, "video");
setter!(retro_set_audio_sample, SAMPLE, Sample, "sample");
setter!(retro_set_audio_sample_batch, BATCH, Batch, "batch");
setter!(retro_set_input_poll, POLL, Poll, "poll");
setter!(retro_set_input_state, INPUT, Input, "input");

impl Core {
    fn has_rtc(&self) -> bool {
        self.scenario.starts_with("save-rtc")
            || self.scenario == "save-resize"
            || self.scenario.starts_with("state-context")
    }

    fn has_ram(&self) -> bool {
        (self.scenario.starts_with("save-") && self.scenario != "save-rtc-only")
            || self.scenario.starts_with("state-context")
    }

    fn request<T>(&self, command: u32, data: &mut T) -> bool {
        self.environment.unwrap()(command, ptr::from_mut(data).cast())
    }

    fn check_off_thread(&self) {
        let env = self.environment.unwrap();
        let accepted =
            std::thread::spawn(move || env(GET_CAN_DUPE, ptr::from_mut(&mut false).cast()))
                .join()
                .unwrap();
        assert!(!accepted);
    }

    fn shutdown(&self) {
        assert!(self.environment.unwrap()(SHUTDOWN, ptr::null_mut()));
    }

    fn directory(&self, command: u32) -> *const c_char {
        let mut path: *const c_char = ptr::null();
        assert!(self.request(command, &mut path));
        assert!(!path.is_null());
        path
    }

    fn probe_storage(&mut self, stage: Option<&str>) {
        if self.observing() {
            self.observe_storage();
            return;
        }
        self.check_option(stage);
        assert_eq!(self.directory(GET_SYSTEM_DIRECTORY), self.system);
        assert_eq!(self.directory(GET_SAVE_DIRECTORY), self.save);
    }
}

#[unsafe(no_mangle)]
extern "C" fn retro_set_environment(callback: Environment) {
    // RetroArch 1.22.2 probes the core again inside SET_SYSTEM_AV_INFO.
    // Answer that synchronous probe without replacing the live session's route.
    if CORE.with(|slot| slot.try_borrow().is_err()) {
        let mut probe = Core {
            scenario: scenario(),
            environment: Some(callback),
            ..Core::default()
        };
        if probe.observing() {
            trace("environment nested=true");
            probe.observe_registration();
            return;
        }
    }
    with_core(|core| {
        trace("environment");
        core.environment = Some(callback);
        if core.observing() {
            core.observe_registration();
            return;
        }
        if core.scenario == "play" {
            assert!(callback(GET_VARIABLE, ptr::null_mut()));
            assert!(callback(SET_VARIABLES, ptr::null_mut()));
            let mut missing = Variable {
                key: c"unknown".as_ptr(),
                value: c"not cleared".as_ptr(),
            };
            assert!(core.request(GET_VARIABLE, &mut missing));
            assert!(missing.value.is_null());
        }
        if core.scenario.starts_with("save-subsystem") {
            core.register_subsystem();
        }
        core.register_options();
        if core.scenario != "requires-content" {
            assert!(core.request(SET_SUPPORT_NO_GAME, &mut true));
        }
        assert!(!core.request(0x7fff, &mut 0u32));
        let mut log = LogCallback { log: None };
        if !core.request(GET_LOG_INTERFACE, &mut log) {
            eprintln!("diagnostic: logging to stderr");
            trace("stderr");
        } else if core.scenario == "capabilities" {
            capabilities::log_probe(log);
        }
        core.system = core.directory(GET_SYSTEM_DIRECTORY);
        core.save = core.directory(GET_SAVE_DIRECTORY);
        for path in [core.system, core.save] {
            // SAFETY: The directory requests returned non-null frontend C strings.
            trace(unsafe { CStr::from_ptr(path) }.to_str().unwrap());
        }
        if core.scenario == "off-thread-setter" {
            core.check_off_thread();
        }
        if core.scenario == "shutdown-setter" {
            core.shutdown();
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_get_system_info(out: *mut SystemInfo) {
    // Metadata is callable at any time, including during an AV change.
    let scenario = scenario();
    trace("metadata");
    let info = SystemInfo {
        name: if scenario == "flycast-pad" {
            c"Flycast"
        } else if scenario.starts_with("save-detect-") {
            c"mGBA"
        } else if scenario.starts_with("save-genesis-") {
            c"Genesis Plus GX"
        } else {
            c"Diagnostic"
        }
        .as_ptr(),
        version: c"1".as_ptr(),
        extensions: c"diag".as_ptr(),
        need_fullpath: matches!(scenario.as_str(), "path" | "observe-path" | "save-path"),
        block_extract: false,
    };
    // SAFETY: The frontend supplies writable retro_system_info storage.
    unsafe { out.write(info) };
}

#[unsafe(no_mangle)]
extern "C" fn retro_init() {
    with_core(|core| {
        trace("init");
        core.probe_storage(Some("init"));
        if core.scenario == "state-playlist" {
            core.register_playlist();
        }
        if core.scenario == "off-thread-init" {
            core.check_off_thread();
        }
        if core.scenario == "shutdown-init" {
            core.shutdown();
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_load_game(game: *const GameInfo) -> bool {
    with_core(|core| {
        trace("load");
        if core.observing() {
            // SAFETY: retro_load_game lends a valid descriptor or a null pointer.
            return core.observe_load(unsafe { game.as_ref() });
        }
        assert!(VIDEO.get().is_some() && BATCH.get().is_some() && SAMPLE.get().is_some());
        assert!(POLL.get().is_some() && INPUT.get().is_some());
        assert!(core.request(SET_PERFORMANCE_LEVEL, &mut 2u32));
        match core.scenario.as_str() {
            "firmware" | "firmware-free" => {
                // SAFETY: The system directory string remains valid through load.
                let root = unsafe { CStr::from_ptr(core.system) }.to_str().unwrap();
                let root = std::path::Path::new(root);
                let count = std::fs::read_dir(root).unwrap().count();
                if core.scenario == "firmware-free" {
                    return count == 0;
                }
                let path = root.join("gba_bios.bin");
                if count != 1 || path.is_symlink() {
                    return false;
                }
                let Ok(bytes) = std::fs::read(path) else {
                    return false;
                };
                if bytes.len() != 16 * 1024 {
                    return false;
                }
                core.firmware_color = bytes
                    .iter()
                    .fold(0u16, |acc, &b| acc.wrapping_add(u16::from(b)))
                    & 0x7fff;
                trace("firmware loaded");
            }
            "diff-channels" | "diff-null" | "diff-missing" => {
                SAVE_RAM.with(|ram| ram[0].set(u8::from(!core.check_option(None))))
            }
            "frame-clock" => core.register_frame_time(),
            "capabilities" | "four-pads" | "flycast-pad" | "descriptor-pads" => {
                core.register_capabilities()
            }
            "gles2" => {
                core.register_capabilities();
                return core.request_render();
            }
            "gl-core" | "gl-core-43" | "gl-rejected" => return core.request_render(),
            "path" | "memory" | "save-path" => {
                assert!(!game.is_null());
                // SAFETY: Non-null game information is valid for this call.
                let game = unsafe { &*game };
                if matches!(core.scenario.as_str(), "path" | "save-path") {
                    assert!(!game.path.is_null());
                    // SAFETY: need_fullpath guarantees a readable UTF-8 path.
                    let path = unsafe { CStr::from_ptr(game.path) }.to_str().unwrap();
                    assert_eq!(std::fs::read(path).unwrap(), b"test\0data");
                } else {
                    assert!(!game.data.is_null());
                    assert_eq!(game.size, 9);
                    // SAFETY: The frontend lends size bytes for memory content.
                    let bytes =
                        unsafe { std::slice::from_raw_parts(game.data.cast::<u8>(), game.size) };
                    assert_eq!(bytes, b"test\0data");
                }
                assert!(core.request(SET_PIXEL_FORMAT, &mut 2u32)); // RGB565
            }
            name if name.starts_with("save-") => {
                // SAFETY: A non-null descriptor is readable during load.
                let game = unsafe { game.as_ref() }.expect("save scenario requires content");
                assert!(!game.data.is_null() && game.size > 0);
            }
            "xrgb" => {
                assert!(game.is_null());
                assert!(core.request(SET_PIXEL_FORMAT, &mut 1u32));
                assert!(!core.request(SET_PIXEL_FORMAT, &mut 0x7fff_ffffu32));
            }
            _ => assert!(game.is_null()),
        }
        if core.scenario == "off-thread-load" {
            core.check_off_thread();
        }
        if core.scenario == "shutdown-load" {
            core.shutdown();
        }
        core.scenario != "reject-load"
    })
}

#[unsafe(no_mangle)]
extern "C" fn retro_get_system_av_info(out: *mut AvInfo) {
    with_core(|core| {
        let info = AvInfo {
            geometry: Geometry {
                width: 2,
                height: 2,
                max_width: 2,
                max_height: 2,
                aspect: 0.0,
            },
            timing: Timing {
                fps: if core.scenario == "invalid-av" {
                    0.0
                } else {
                    60.0
                },
                sample_rate: if core.scenario == "silent" {
                    0.0
                } else {
                    48000.0
                },
            },
        };
        if core.observing() {
            trace(&format!("av {}", info.fields()));
        } else {
            trace("av");
        }
        // SAFETY: The frontend supplies writable retro_system_av_info storage.
        unsafe { out.write(info) };
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_get_memory_data(id: u32) -> *mut c_void {
    // Cell permits frontend writes between calls without borrowing Core.
    with_core(|core| match id {
        257..=259 if core.scenario.starts_with("save-subsystem") => {
            SAVE_RAM.with(|ram| ram[(id - 256) as usize].as_ptr().cast())
        }
        RETRO_MEMORY_SYSTEM_RAM
            if matches!(core.scenario.as_str(), "diff-null" | "state-memory-invalid")
                && core.frame == 2 =>
        {
            ptr::null_mut()
        }
        RETRO_MEMORY_SYSTEM_RAM
            if core.scenario.starts_with("diff") || core.scenario.starts_with("state-memory") =>
        {
            SAVE_RAM.with(|ram| ram.as_ptr().cast_mut().cast())
        }
        RETRO_MEMORY_VIDEO_RAM
            if core.scenario == "diff" || core.scenario.starts_with("state-memory") =>
        {
            VIDEO_RAM.as_ptr().cast_mut().cast()
        }
        RETRO_MEMORY_SAVE_RAM if core.has_ram() && core.scenario != "save-null" => {
            SAVE_RAM.with(|ram| ram.as_ptr().cast_mut().cast())
        }
        RETRO_MEMORY_RTC if core.has_rtc() && core.scenario != "save-rtc-null" => {
            RTC.with(|rtc| rtc.as_ptr().cast_mut().cast())
        }
        _ => ptr::null_mut(),
    })
}

#[unsafe(no_mangle)]
extern "C" fn retro_get_memory_size(id: u32) -> usize {
    with_core(|core| match id {
        257..=259 if core.scenario.starts_with("save-subsystem") => {
            trace(&format!("memory={id}"));
            usize::from(!(id == 258 && core.frame > 0 && core.scenario == "save-subsystem-resize"))
        }
        RETRO_MEMORY_SAVE_RAM if core.scenario.starts_with("save-subsystem") => 1,
        RETRO_MEMORY_SYSTEM_RAM if core.scenario == "diff-missing" && core.frame == 2 => 0,
        RETRO_MEMORY_SYSTEM_RAM
            if core.scenario.starts_with("diff") || core.scenario.starts_with("state-memory") =>
        {
            SAVE_RAM.with(Vec::len)
        }
        RETRO_MEMORY_VIDEO_RAM
            if core.scenario == "diff" || core.scenario.starts_with("state-memory") =>
        {
            VIDEO_RAM.len()
        }
        RETRO_MEMORY_SAVE_RAM if core.has_ram() => {
            if core.frame > 0 {
                match core.scenario.as_str() {
                    "save-detect-none" | "save-genesis-none" | "save-disappears" => return 0,
                    "save-genesis-trimmed" => return 285,
                    "save-genesis-invalid" => return 65_537,
                    "save-resize" | "save-detect-invalid" => return 3,
                    "save-detect-flash" => return 64 * 1024,
                    "save-detect-sram" => return 32 * 1024,
                    _ => (),
                }
            }
            if core.scenario.starts_with("save-genesis-") {
                return 64 * 1024;
            }
            SAVE_RAM.with(Vec::len)
        }
        RETRO_MEMORY_RTC if core.has_rtc() => {
            trace("rtc-size");
            if (core.scenario == "save-rtc-resize" && core.frame > 0)
                || (core.scenario == "state-context-resize" && core.frame > 1)
            {
                return 1;
            }
            RTC.with(|rtc| rtc.len())
        }
        _ => 0,
    })
}

fn resized() -> Geometry {
    Geometry {
        width: 1,
        height: 2,
        max_width: 2,
        max_height: 2,
        aspect: 1.5,
    }
}

fn new_av() -> AvInfo {
    AvInfo {
        geometry: Geometry {
            width: 3,
            height: 1,
            max_width: 3,
            max_height: 2,
            aspect: 0.0,
        },
        timing: Timing {
            fps: 50.0,
            sample_rate: 44100.0,
        },
    }
}

#[unsafe(no_mangle)]
extern "C" fn retro_run() {
    with_core(|core| {
        if core.observing() {
            core.observe_frame();
            return;
        }
        trace("run");
        if core.scenario == "frame-clock" {
            return;
        }
        if matches!(core.scenario.as_str(), "gl-core" | "gles2" | "gl-rejected") {
            return core.hardware_frame();
        }
        if core.scenario == "log-steps" {
            let mut callback = LogCallback { log: None };
            assert!(core.request(GET_LOG_INTERFACE, &mut callback));
            let log = callback.log.unwrap();
            for level in 0..=3 {
                // SAFETY: The frontend supplied this logger; the format takes no arguments.
                unsafe { log(level, c"diagnostic step".as_ptr()) };
            }
        }
        if core.scenario == "flycast-pad" {
            let mut updated = false;
            assert!(core.request(GET_VARIABLE_UPDATE, &mut updated));
            trace(&format!("expansion refresh={updated}"));
            core.check_option(None);
        }
        if core.frame == 0 && core.testing_options() {
            core.step_options();
        }
        POLL.get().unwrap()();
        if matches!(core.scenario.as_str(), "diff" | "diff-channels") {
            // The second core polls twice. A changes video and RAM; audio can follow B instead.
            let second = !core.check_option(None);
            if second {
                POLL.get().unwrap()();
            }
            let value = if second {
                INPUT.get().unwrap()(0, 1, 0, 8)
            } else {
                0
            };
            SAVE_RAM.with(|ram| ram[2].set(value as u8));
            let audio = if second && core.scenario == "diff-channels" {
                INPUT.get().unwrap()(0, 1, 0, 0)
            } else {
                value
            };
            SAMPLE.get().unwrap()(0, -audio);
            let pixels = [0u16, 0, 99, 0, value as u16, 99];
            VIDEO.get().unwrap()(pixels.as_ptr().cast(), 2, 2, 6);
            return;
        }
        let axis = INPUT.get().unwrap()(1, 5, 1, 0); // right analog X
        // Simulate a candidate dropping P2's right stick.
        let axis = if core.scenario == "four-pads" && !core.check_option(None) {
            0
        } else {
            axis
        };
        let button = INPUT.get().unwrap()(0, 1, 0, 8); // joypad A
        if matches!(core.scenario.as_str(), "capabilities" | "descriptor-pads") {
            core.trace_playback_targets();
        }
        if core.scenario == "capabilities" {
            core.check_capabilities(button);
        }
        let video = VIDEO.get().unwrap();
        let pixels = [1u16, 2, 99, 3, 4, 99];
        if core.scenario.starts_with("save-") {
            if core.has_rtc() {
                RTC.with(|rtc| {
                    if core.frame == 0 {
                        trace(&format!("rtc={:?}", rtc.each_ref().map(Cell::get)));
                    }
                    for byte in rtc {
                        byte.set(byte.get().wrapping_add(1));
                    }
                });
            }
            SAVE_RAM.with(|ram| {
                if core.frame == 0 {
                    let initial = std::array::from_fn::<_, 4, _>(|i| ram[i].get());
                    trace(&format!("initial={initial:?}"));
                }
                for byte in &ram[..4] {
                    byte.set(byte.get().wrapping_add(1));
                }
            });
            core.frame = core.frame.wrapping_add(1);
            let bad_step = core.scenario == "save-bad-step" && core.frame == 2;
            video(pixels.as_ptr().cast(), 2, 2, if bad_step { 2 } else { 6 });
            if matches!(
                core.scenario.as_str(),
                "save-shutdown" | "save-rtc-shutdown"
            ) {
                core.shutdown();
            }
            return;
        }
        match core.scenario.as_str() {
            "firmware" | "firmware-free" => {
                video([core.firmware_color; 4].as_ptr().cast(), 2, 2, 4);
                return;
            }
            "silent" => {
                video(pixels.as_ptr().cast(), 2, 2, 6);
                return;
            }
            "xrgb" => {
                video([1u32, 2, 3, 4].as_ptr().cast(), 2, 2, 8);
                return;
            }
            "skip-video" => {
                if core.frame == 0 {
                    let color = if button == 0 { 0x03e0u16 } else { 0x7c00 };
                    video([color; 4].as_ptr().cast(), 2, 2, 4);
                }
                core.frame += 1;
                return;
            }
            "initial-null" => {
                if core.frame == 1 {
                    let mut supported = false;
                    assert!(core.request(GET_CAN_DUPE, &mut supported) && supported);
                }
                if core.frame == 2 {
                    video(pixels.as_ptr().cast(), 2, 2, 6);
                } else {
                    video(ptr::null(), 2, 2, 6);
                }
                core.frame += 1;
                return;
            }
            "unnegotiated-repeat" => {
                video(pixels.as_ptr().cast(), 2, 2, 6);
                video(ptr::null(), 2, 2, 6);
                return;
            }
            "off-thread" | "bad-step-and-unload" => {
                core.check_off_thread();
                return;
            }
            "short-pitch" | "zero-pitch" => {
                // Both malformed strides still leave every pixel in bounds.
                let pitch = if core.scenario == "short-pitch" { 2 } else { 0 };
                video(pixels.as_ptr().cast(), 2, 2, pitch);
                return;
            }
            "panic-input" => {
                assert_eq!((axis, button), (0, 0));
                assert_eq!(BATCH.get().unwrap()([0, 0].as_ptr(), 1), 0);
                return;
            }
            "panic-av" => {
                assert!(!core.request(SET_SYSTEM_AV_INFO, &mut new_av()));
                return;
            }
            "reject-geometry" => {
                let mut oversized = Geometry {
                    width: 3,
                    max_width: 3,
                    ..resized()
                };
                // SET_GEOMETRY cannot raise the negotiated maximum, even if supplied.
                assert!(!core.request(SET_GEOMETRY, &mut oversized));
            }
            "panic-video" => {
                let mut can_repeat = true;
                assert!(core.request(GET_CAN_DUPE, &mut can_repeat) && !can_repeat);
            }
            "path" => SAMPLE.get().unwrap()(axis, button),
            _ => {
                let samples = [axis, button, -7, core.frame as i16];
                let count = BATCH.get().unwrap()(samples.as_ptr(), 2);
                if core.scenario == "panic-audio" {
                    assert_eq!(count, 0);
                    return;
                }
                assert_eq!(count, 2);
            }
        }
        match core.frame {
            0 => video(pixels.as_ptr().cast(), 2, 2, 6),
            1 => {
                let mut can_repeat = false;
                assert!(core.request(GET_CAN_DUPE, &mut can_repeat) && can_repeat);
                video(ptr::null(), 2, 2, 6);
            }
            _ => {
                assert!(core.request(SET_GEOMETRY, &mut resized()));
                assert!(core.request(SET_SYSTEM_AV_INFO, &mut new_av()));
                video(pixels.as_ptr().cast(), 3, 1, 6);
                core.shutdown();
            }
        }
        core.frame += 1;
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_reset() {
    with_core(|core| {
        trace("reset");
        core.probe_storage(None);
        core.frame = 0;
        core.observation.previous_frame = false;
        if matches!(
            core.scenario.as_str(),
            "reset-shutdown" | "save-reset-shutdown"
        ) {
            core.shutdown();
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_unload_game() {
    with_core(|core| {
        trace("unload");
        core.observation.loaded = false;
        if core.scenario == "off-thread-load" {
            // A failed load must not leave hardware negotiation open during cleanup.
            core.request_render();
        }
        if core.scenario == "off-thread-unload" {
            core.check_off_thread();
        }
        if matches!(
            core.scenario.as_str(),
            "bad-unload" | "bad-step-and-unload" | "save-bad-unload"
        ) {
            VIDEO.get().unwrap()([1u16; 4].as_ptr().cast(), 2, 2, 2);
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn retro_deinit() {
    with_core(|core| {
        trace("deinit");
        if !core.persistent.is_null() {
            // SAFETY: The persistent left-hand component is valid through deinit.
            let first = unsafe { *core.persistent };
            trace(&format!("persistent={first}"));
        }
        core.probe_storage(None);
        if core.scenario == "off-thread-deinit" {
            core.check_off_thread();
        }
    });
}
