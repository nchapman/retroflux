//! Exercise the generated ABI with an emulator independent of Pulse and the loader.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::Mutex;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, Device, Emulator, FrameContext, Geometry,
    Pixels, Step, StereoSample,
};

static PAIRS: [[i16; 2]; 3] = [[i16::MIN, i16::MAX], [5, -7], [-8, 0]];

struct Probe(u8);

impl Emulator for Probe {
    const INFO: CoreInfo = CoreInfo {
        name: "Probe",
        version: "1",
        extensions: &["a", "b"],
        supports_no_content: true,
    };

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Ok(Self(match content {
            Content::None => 0,
            Content::Bytes([]) => 1,
            Content::Bytes([mode]) => *mode,
            _ => return Err("invalid".into()),
        }))
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: Some(1.5),
            },
            frames_per_second: 50.,
            sample_rate_hz: 44100.,
        }
    }

    fn reset(&mut self) {
        self.0 = 0;
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        match self.0 {
            2 => panic!("frame panic"),
            3 => return Ok(Step::Shutdown),
            4 => return Err("frame error".into()),
            5 => frame.present(Pixels::Rgb565(&[[42]])),
            8 => {
                frame.write_audio_pairs(&[])?;
                frame.write_audio_pairs(&PAIRS)?;
                return Ok(Step::Continue);
            }
            _ => frame.present(Pixels::Xrgb8888(&[[self.0.into()]])),
        }
        let left = frame.input(
            2,
            Control {
                device: Device::Joypad,
                index: 0,
                id: 7,
            },
        );
        frame.write_audio(&[StereoSample { left, right: -left }])?;
        Ok(Step::Continue)
    }
}

export_core!(Probe, Xrgb8888);

// SAFETY: these link to the above macro expansion, checked against sys::Exports.
unsafe extern "C" {
    fn retro_api_version() -> u32;
    fn retro_get_system_info(out: *mut sys::retro_system_info);
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_load_game_special(kind: u32, info: *const sys::retro_game_info, count: usize) -> bool;
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_input_state(cb: sys::retro_input_state_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_set_audio_sample_batch(cb: sys::retro_audio_sample_batch_t);
    fn retro_set_audio_sample(cb: sys::retro_audio_sample_t);
    fn retro_set_controller_port_device(port: u32, device: u32);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_reset();
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

static SERIAL: Mutex<()> = Mutex::new(());
thread_local! { static LOG: RefCell<Log> = RefCell::default(); }

#[derive(Default)]
struct Log {
    reject: bool,
    reenter: bool,
    commands: Vec<u32>,
    polls: usize,
    pixels: Vec<u32>,
    samples: Vec<(i16, i16)>,
    batch: Option<[i16; 2]>,
    borrowed_batches: Vec<(bool, usize)>,
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    LOG.with_borrow_mut(|log| {
        log.commands.push(cmd);
        // SAFETY: the exporter supplies the indicated payload for each command.
        unsafe {
            match cmd {
                sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => !log.reject && *data.cast::<bool>(),
                sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => {
                    !log.reject
                        && *data.cast::<sys::retro_pixel_format>()
                            == sys::RETRO_PIXEL_FORMAT_XRGB8888
                }
                _ => false,
            }
        }
    })
}

extern "C" fn poll() {
    let reenter = LOG.with_borrow_mut(|log| {
        log.polls += 1;
        log.reenter
    });
    if reenter {
        // SAFETY: deliberately probe the reentry guard with no pointers.
        unsafe { retro_run() };
    }
}

extern "C" fn input(port: u32, device: u32, index: u32, id: u32) -> i16 {
    if (port, device, index, id) == (2, sys::RETRO_DEVICE_JOYPAD, 0, 7) {
        1
    } else {
        0
    }
}

unsafe extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    if (width, height, pitch) == (1, 1, 4) {
        // SAFETY: the negotiated software frame has one native u32 pixel.
        let pixel = unsafe { data.cast::<u32>().read_unaligned() };
        LOG.with_borrow_mut(|log| log.pixels.push(pixel));
    }
}

extern "C" fn sample(left: i16, right: i16) {
    LOG.with_borrow_mut(|log| log.samples.push((left, right)));
}

fn start(reject: bool) {
    LOG.set(Log {
        reject,
        ..Log::default()
    });
    // SAFETY: callbacks live for the process; SERIAL grants exclusive use.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample(Some(sample));
        retro_init();
    }
}

fn load(bytes: &[u8]) -> bool {
    let game = sys::retro_game_info {
        path: ptr::null(),
        data: bytes.as_ptr().cast(),
        size: bytes.len(),
        meta: ptr::null(),
    };
    // SAFETY: the struct and byte slice outlive the call.
    unsafe { retro_load_game(&game) }
}

#[test]
fn metadata_is_available_before_init_but_av_tracks_loaded_content() {
    let _guard = SERIAL.lock().unwrap();
    // SAFETY: the exporter accepts null outputs or aligned writable structs.
    // Its metadata strings are static, NUL-terminated and checked for null below.
    unsafe {
        assert_eq!(retro_api_version(), sys::RETRO_API_VERSION);
        retro_get_system_info(ptr::null_mut());
        let mut info = std::mem::zeroed::<sys::retro_system_info>();
        info.need_fullpath = true;
        info.block_extract = true;
        retro_get_system_info(&mut info);
        for (value, expected) in [
            (info.library_name, c"Probe"),
            (info.library_version, c"1"),
            (info.valid_extensions, c"a|b"),
        ] {
            assert!(!value.is_null());
            assert_eq!(CStr::from_ptr(value), expected);
        }
        assert!(!info.need_fullpath && !info.block_extract);

        start(false);
        assert!(load(&[1]));
        retro_get_system_av_info(ptr::null_mut());
        let mut av = std::mem::zeroed::<sys::retro_system_av_info>();
        retro_get_system_av_info(&mut av);
        let g = av.geometry;
        assert_eq!(
            (g.base_width, g.base_height, g.max_width, g.max_height),
            (1, 1, 1, 1)
        );
        assert_eq!(g.aspect_ratio, 1.5);
        assert_eq!((av.timing.fps, av.timing.sample_rate), (50., 44100.));

        retro_unload_game();
        // Reuse the populated output to catch any stale fields after unload.
        retro_get_system_av_info(&mut av);
        let g = av.geometry;
        assert_eq!(
            (g.base_width, g.base_height, g.max_width, g.max_height),
            (0, 0, 0, 0)
        );
        assert_eq!(g.aspect_ratio, 0.);
        assert_eq!((av.timing.fps, av.timing.sample_rate), (0., 0.));
        retro_deinit();
    }
}

#[test]
fn unsupported_and_duplicate_loads_do_not_replace_content() {
    let _guard = SERIAL.lock().unwrap();
    let empty = sys::retro_game_info {
        path: ptr::null(),
        data: ptr::null(),
        size: 0,
        meta: ptr::null(),
    };
    // SAFETY: the descriptor is live and declares no bytes to dereference.
    unsafe {
        assert!(!retro_load_game(&empty));
        start(false);
        assert!(!retro_load_game_special(u32::MAX, &empty, 1));
        assert!(retro_load_game(&empty));
        assert!(!load(&[42]));
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    // Empty content is mode 1, distinct from no content (mode 0).
    assert_eq!(LOG.take().pixels, [1]);
}

#[test]
fn negotiation_empty_content_reset_and_disconnected_joypad() {
    let _guard = SERIAL.lock().unwrap();
    start(true);
    // SAFETY: serialized lifecycle, no frontend storage retained across calls.
    unsafe {
        assert!(!retro_load_game(ptr::null()));
        assert!(!load(&[]));
        retro_deinit();
        start(false);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        retro_unload_game();
        assert!(!load(&[1, 2]));
        assert!(load(&[]));
        retro_set_controller_port_device(2, 0);
        retro_run();
        retro_set_controller_port_device(2, sys::RETRO_DEVICE_JOYPAD);
        retro_reset();
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(
        log.commands,
        [
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME,
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
        ]
    );
    assert_eq!(log.polls, 3);
    assert_eq!(log.pixels, [0, 1, 0]);
    assert_eq!(log.samples, [(1, -1), (0, 0), (1, -1)]);
}

#[test]
fn panic_shutdown_error_wrong_format_and_invalid_calls_stop_once() {
    let _guard = SERIAL.lock().unwrap();
    for mode in 2..=7 {
        start(false);
        assert!(load(&[mode]));
        if mode == 6 {
            LOG.with_borrow_mut(|log| log.reenter = true);
        }
        if mode == 7 {
            // SAFETY: probe the owner guard without passing pointers.
            std::thread::spawn(|| unsafe { retro_run() })
                .join()
                .unwrap();
        }
        // SAFETY: owner-thread calls with valid registered callbacks.
        unsafe {
            retro_run();
            retro_run();
            retro_unload_game();
            retro_deinit();
        }
        let log = LOG.take();
        assert_eq!(
            log.commands,
            [
                sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME,
                sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
                sys::RETRO_ENVIRONMENT_SHUTDOWN
            ]
        );
        assert_eq!(log.polls, usize::from(mode != 7));
        assert!(log.pixels.is_empty() && log.samples.is_empty());
    }
}

#[test]
fn borrowed_audio_reaches_the_batch_callback_in_place_and_counts_stereo_frames() {
    extern "C" fn accept(data: *const i16, frames: usize) -> usize {
        let borrowed = data == PAIRS.as_flattened().as_ptr();
        LOG.with_borrow_mut(|log| log.borrowed_batches.push((borrowed, frames)));
        frames
    }

    let _guard = SERIAL.lock().unwrap();
    start(false);
    assert!(load(&[8]));
    // SAFETY: the static callback only compares addresses during the call.
    unsafe {
        retro_set_audio_sample_batch(Some(accept));
        retro_run();
        retro_set_audio_sample_batch(None);
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(log.borrowed_batches, [(true, PAIRS.len())]);
    assert_eq!(log.samples, PAIRS.map(|[left, right]| (left, right)));
    assert!(!log.commands.contains(&sys::RETRO_ENVIRONMENT_SHUTDOWN));
}

unsafe extern "C" fn short_batch(data: *const i16, frames: usize) -> usize {
    if frames == 1 {
        // SAFETY: a single interleaved frame has two readable channels.
        let channels = unsafe { [*data, *data.add(1)] };
        LOG.with_borrow_mut(|log| log.batch = Some(channels));
    }
    0
}

#[test]
fn short_batch_ends_the_session_without_retrying_as_single_samples() {
    let _guard = SERIAL.lock().unwrap();
    start(false);
    assert!(load(&[1]));
    // SAFETY: serialized calls with a static batch callback and live content.
    unsafe {
        retro_set_audio_sample_batch(Some(short_batch));
        retro_run();
        retro_run();
        retro_unload_game();
        retro_deinit();
    }
    let log = LOG.take();
    assert_eq!(log.batch, Some([1, -1]));
    assert!(log.samples.is_empty());
    assert_eq!(log.polls, 1);
    assert_eq!(log.commands.last(), Some(&sys::RETRO_ENVIRONMENT_SHUTDOWN));
}

#[test]
fn trace_is_opt_in_and_records_the_actual_batch_response() {
    // Isolate the process-wide trace setting without mutating the test runner's environment.
    use std::io::Write;
    struct TraceFile(std::path::PathBuf);
    impl Drop for TraceFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "retroflux-export-{}-{stamp}.trace",
        std::process::id()
    ));
    let mut file = std::fs::File::create_new(&path).unwrap();
    let path = TraceFile(path);
    file.write_all(b"existing\n").unwrap();
    drop(file);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "short_batch_ends_the_session_without_retrying_as_single_samples",
        ])
        .env("RETROFLUX_TRACE", &path.0)
        .output()
        .unwrap();
    let trace = std::fs::read_to_string(&path.0).unwrap();
    assert!(output.status.success(), "{output:?}");
    if cfg!(feature = "oracle") {
        assert_eq!(
            trace,
            "existing
environment
no_game requested=true accepted=true
register callback=poll
register callback=input
register callback=video
register callback=sample
init
load
pixel requested=xrgb8888 accepted=true
content mode=memory loaded=true
register callback=batch
run frame=0
poll
video format=xrgb8888 width=1 height=1 pitch=4 duplicate=false
input port=2 device=1 index=0 id=7 value=1
audio submitted=1 consumed=0
unload
deinit
"
        );
    } else {
        assert_eq!(trace, "existing\n");
    }
}
