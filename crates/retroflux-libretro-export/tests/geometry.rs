//! Nominal display geometry and exact software frames in native sessions and the generated ABI.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use std::sync::Mutex;

use retroflux_core::{AudioSink, AvSink, Host, StereoSample, VideoFrame, VideoSink};
use retroflux_libretro_export::{VideoGeometry, export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, Execution, FrameContext, Geometry, LoadConfig,
    LoadContent, NativeSession, PixelFormat, Step, Video,
};

const fn mode(width: u32, height: u32) -> AvInfo {
    AvInfo {
        geometry: Geometry {
            width,
            height,
            aspect_ratio: Some(4. / 3.),
        },
        frames_per_second: 60.,
        sample_rate_hz: 32000.,
    }
}

struct Raster(AvInfo);

impl Emulator for Raster {
    const VIDEO: Video = Video::software(PixelFormat::Rgb565);
    const INFO: CoreInfo = CoreInfo {
        name: "Raster",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(INITIAL.get()))
    }

    fn av_info(&self) -> AvInfo {
        self.0
    }

    fn video_scale(&self) -> u32 {
        SCALE.get()
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        for next in REQUESTS.take() {
            let accepted = frame.configure(next);
            RESULTS.with_borrow_mut(|results| results.push(accepted));
            if accepted {
                self.0 = next;
            }
        }
        if !frame.repeat_frame() {
            let g = self.0.geometry;
            let (width, height) = OVERRIDE.take().unwrap_or((g.width, g.height));
            let stride = width as usize + 4;
            let pixels = vec![0u16; stride * height as usize];
            frame.present_rgb565(&pixels, width, height, stride)?;
        }
        Ok(Step::Continue)
    }
}

export_core!(
    Raster,
    geometry = VideoGeometry::bounded(512, 239).with_base_width(256),
);

// SAFETY: declarations link to the signature-checked generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

static SERIAL: Mutex<()> = Mutex::new(());
thread_local! {
    static INITIAL: Cell<AvInfo> = const { Cell::new(mode(256, 224)) };
    static SCALE: Cell<u32> = const { Cell::new(1) };
    static REQUESTS: Cell<Vec<AvInfo>> = const { Cell::new(Vec::new()) };
    static OVERRIDE: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    static RESULTS: RefCell<Vec<bool>> = RefCell::default();
    static ACCEPT: Cell<bool> = const { Cell::new(false) };
    static UPDATES: RefCell<Vec<sys::retro_system_av_info>> = RefCell::default();
    static VIEWPORTS: RefCell<Vec<sys::retro_game_geometry>> = RefCell::default();
    static VIDEO: RefCell<Vec<(bool, u32, u32, usize)>> = RefCell::default();
    static PROBED_NO_GAME: Cell<bool> = const { Cell::new(false) };
    static REPORTS: Cell<u32> = const { Cell::new(0) };
    static SHUTDOWN: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "C" fn probe(cmd: u32, data: *mut c_void) -> bool {
    if cmd != sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME {
        return false;
    }
    // SAFETY: the export supplies one readable bool for this command.
    PROBED_NO_GAME.set(unsafe { data.cast::<bool>().read() });
    true
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    match cmd {
        sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE => {
            REPORTS.set(REPORTS.get() + 1);
            false
        }
        sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME | sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => {
            true
        }
        sys::RETRO_ENVIRONMENT_SET_GEOMETRY => {
            // SAFETY: SET_GEOMETRY supplies one live geometry structure.
            let geometry = unsafe { *data.cast::<sys::retro_game_geometry>() };
            VIEWPORTS.with_borrow_mut(|updates| updates.push(geometry));
            ACCEPT.get()
        }
        sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
            // SAFETY: the exporter supplies a live AV structure for this command.
            let info = unsafe { *data.cast::<sys::retro_system_av_info>() };
            UPDATES.with_borrow_mut(|updates| updates.push(info));
            // RetroArch probes static metadata and restores the live route
            // while restarting drivers. Neither setter should mutate the game.
            // SAFETY: both callbacks are static and run on the owner thread.
            unsafe {
                retro_set_environment(Some(probe));
                retro_set_environment(Some(environment));
            }
            ACCEPT.get()
        }
        sys::RETRO_ENVIRONMENT_GET_CAN_DUPE => {
            // SAFETY: GET_CAN_DUPE supplies one writable bool.
            unsafe { *data.cast::<bool>() = true };
            true
        }
        sys::RETRO_ENVIRONMENT_SHUTDOWN => {
            SHUTDOWN.set(true);
            true
        }
        _ => false,
    }
}

extern "C" fn poll() {}
extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    VIDEO.with_borrow_mut(|frames| frames.push((data.is_null(), width, height, pitch)));
}

fn init() {
    INITIAL.set(mode(256, 224));
    SCALE.set(1);
    ACCEPT.set(false);
    SHUTDOWN.set(false);
    UPDATES.take();
    VIEWPORTS.take();
    VIDEO.take();
    // SAFETY: SERIAL grants exclusive use; callbacks are static and run synchronously.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_video_refresh(Some(video));
        retro_init();
    }
}

fn load() -> bool {
    // SAFETY: initialized no-content core on the owner thread.
    unsafe { retro_load_game(ptr::null()) }
}

fn stop() {
    // SAFETY: serialized owner-thread teardown.
    unsafe {
        retro_unload_game();
        retro_deinit();
    }
}

fn run(requests: &[AvInfo], expected: &[bool]) {
    REQUESTS.set(requests.to_vec());
    // SAFETY: serialized owner-thread call after load.
    unsafe { retro_run() };
    assert_eq!(RESULTS.take(), expected);
    assert!(!SHUTDOWN.get());
}

fn check_av(info: sys::retro_system_av_info, expected: AvInfo) {
    check_geometry(info.geometry, expected);
    assert_eq!(info.timing.fps, expected.frames_per_second);
    assert_eq!(info.timing.sample_rate, expected.sample_rate_hz);
}

fn check_geometry(g: sys::retro_game_geometry, expected: AvInfo) {
    assert_eq!(
        (g.base_width, g.base_height),
        (256, expected.geometry.height)
    );
    assert_eq!((g.max_width, g.max_height), (512, 239));
    assert_eq!(
        g.aspect_ratio,
        expected.geometry.aspect_ratio.unwrap_or_default()
    );
}

fn current() -> sys::retro_system_av_info {
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: owner-thread call with space for one AV structure, always initialized.
    unsafe {
        retro_get_system_av_info(info.as_mut_ptr());
        info.assume_init()
    }
}

#[test]
fn native_raster_tracks_accepted_width_even_when_overscan_is_rejected() {
    struct Sink;
    impl AvSink for Sink {
        fn configure(&mut self, info: AvInfo) -> bool {
            info.geometry.height == 224
        }
    }
    impl AudioSink for Sink {
        fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
            samples.len()
        }
    }
    impl VideoSink for Sink {
        fn submit_frame(&mut self, frame: VideoFrame<'_>) {
            assert_eq!(frame.format, PixelFormat::Rgb565);
            video(
                frame.data.as_ptr().cast(),
                frame.width,
                frame.height,
                frame.pitch,
            );
        }
    }

    let mut session = NativeSession::<Raster>::load(Content::None).unwrap();
    let mut host = Host {
        av: &mut Sink,
        input: &mut retroflux_recording::Frame::default(),
        audio: &mut Sink,
        video: &mut Sink,
    };
    session.step(&mut host).unwrap();
    REQUESTS.set(vec![mode(512, 224), mode(512, 239)]);
    session.step(&mut host).unwrap();
    assert_eq!(RESULTS.take(), [true, false]);
    assert_eq!(session.av_info(), mode(512, 224));
    REQUESTS.set(vec![mode(256, 224)]);
    session.step(&mut host).unwrap();
    assert_eq!(RESULTS.take(), [true]);
    assert_eq!(session.av_info(), mode(256, 224));
    assert_eq!(
        VIDEO.take(),
        [
            (false, 256, 224, 520),
            (false, 512, 224, 1032),
            (false, 256, 224, 520)
        ]
    );

    // Even hidden pictures must use the accepted raster, not the rejected request.
    let hidden = Execution {
        video: false,
        ..Execution::default()
    };
    session.step_in(&mut host, hidden).unwrap();
    REQUESTS.set(vec![mode(256, 239)]);
    OVERRIDE.set(Some((256, 239)));
    assert!(session.step_in(&mut host, hidden).is_err());
    assert_eq!(RESULTS.take(), [false]);
    assert!(session.is_failed());
    assert!(VIDEO.take().is_empty());
}

#[test]
fn width_changes_are_local_even_when_the_frontend_rejects_overscan() {
    let _guard = SERIAL.lock().unwrap();
    init();
    assert!(load());
    check_av(current(), mode(256, 224));
    run(&[], &[]);
    run(&[mode(512, 224), mode(512, 239)], &[true, false]);
    check_av(current(), mode(512, 224));
    run(&[mode(512, 239)], &[false]); // A rejection preserves the last real frame.
    ACCEPT.set(true);
    run(&[mode(512, 239)], &[true]);
    check_av(current(), mode(512, 239));
    run(&[], &[]);
    run(&[mode(256, 239)], &[true]);
    run(&[mode(256, 224)], &[true]);
    check_av(current(), mode(256, 224));
    stop();
    // Overscan must not cause a driver restart during retro_run.
    assert!(UPDATES.take().is_empty());
    let updates = VIEWPORTS.take();
    assert_eq!(updates.len(), 4);
    for (update, height) in updates.into_iter().zip([239, 239, 239, 224]) {
        check_geometry(update, mode(256, height));
    }
    assert_eq!(
        VIDEO.take(),
        [
            (false, 256, 224, 520),
            (false, 512, 224, 1032),
            (true, 512, 224, 1032),
            (false, 512, 239, 1032),
            (true, 512, 239, 1032),
            (false, 256, 239, 520),
            (false, 256, 224, 520),
        ]
    );
}

#[test]
fn timing_and_aspect_changes_are_atomic_with_the_exact_raster() {
    let _guard = SERIAL.lock().unwrap();
    init();
    assert!(load());
    let mut next = mode(512, 224);
    next.frames_per_second = 50.;
    run(&[next], &[false]); // Refusing timing must refuse the new width too.
    assert!(PROBED_NO_GAME.take());
    check_av(current(), mode(256, 224));
    assert_eq!(VIDEO.take(), [(false, 256, 224, 520)]);
    ACCEPT.set(true);
    run(&[next], &[true]);
    check_av(current(), next);
    assert_eq!(VIDEO.take(), [(false, 512, 224, 1032)]);
    let mut audio = next;
    audio.sample_rate_hz = 48000.;
    let mut aspect = audio;
    aspect.geometry.aspect_ratio = None;
    run(&[audio, aspect, aspect], &[true, true, true]);
    check_av(current(), aspect);
    stop();
    let updates = UPDATES.take();
    let [viewport] = VIEWPORTS.take().try_into().unwrap();
    check_geometry(viewport, aspect);
    assert_eq!(updates.len(), 3);
    for (update, expected) in updates.into_iter().zip([next, next, audio]) {
        check_av(update, expected);
    }
}

#[test]
fn bounds_apply_at_load_and_before_local_or_frontend_negotiation() {
    let _guard = SERIAL.lock().unwrap();
    init();
    let invalid = [mode(513, 224), mode(256, 240), mode(0, 224)];
    for initial in invalid {
        INITIAL.set(initial);
        assert!(!load());
        assert_eq!(REPORTS.take(), 1, "diagnose invalid initial geometry");
        let g = current().geometry;
        assert_eq!(
            (g.base_width, g.base_height, g.max_width, g.max_height),
            (0, 0, 0, 0)
        );
    }
    INITIAL.set(mode(512, 239));
    assert!(load());
    ACCEPT.set(true);
    run(&invalid, &[false; 3]);
    check_av(current(), mode(512, 239));
    // SAFETY: unload the first session on the owner thread before loading again.
    unsafe { retro_unload_game() };
    INITIAL.set(mode(256, 224));
    assert!(load());
    run(&[], &[]);
    check_av(current(), mode(256, 224));
    stop();
    assert!(UPDATES.take().is_empty());
    assert!(VIEWPORTS.take().is_empty());
    assert_eq!(
        VIDEO.take(),
        [(false, 512, 239, 1032), (false, 256, 224, 520)]
    );
}

#[test]
fn a_scaled_load_enlarges_only_its_own_maxima() {
    let _guard = SERIAL.lock().unwrap();
    init();
    SCALE.set(2);
    assert!(load());
    ACCEPT.set(true);
    run(&[mode(1024, 478), mode(1025, 478)], &[true, false]);
    let g = current().geometry;
    assert_eq!((g.base_width, g.max_width, g.max_height), (256, 1024, 478));
    // SAFETY: unload the first session on the owner thread before loading again.
    unsafe { retro_unload_game() };
    SCALE.set(1);
    assert!(load());
    check_av(current(), mode(256, 224));
    run(&[mode(1024, 478)], &[false]);
    // SAFETY: as above.
    unsafe { retro_unload_game() };
    for invalid in [0, u32::MAX] {
        SCALE.set(invalid);
        assert!(!load());
    }
    stop();
}

#[test]
fn in_bounds_pixels_must_still_match_the_last_accepted_sdk_mode() {
    let _guard = SERIAL.lock().unwrap();
    for (requests, pixels) in [
        (vec![], (512, 224)),               // Unannounced wide frame.
        (vec![mode(512, 224)], (256, 224)), // Nominal width isn't the accepted width.
        (vec![mode(256, 239)], (256, 239)), // Rejected height.
    ] {
        init();
        assert!(load());
        OVERRIDE.set(Some(pixels));
        REQUESTS.set(requests);
        // SAFETY: serialized owner-thread call after load.
        unsafe { retro_run() };
        assert!(SHUTDOWN.get());
        assert!(VIDEO.take().is_empty());
        RESULTS.take();
        stop();
    }
}
