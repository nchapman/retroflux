//! Drive the generated C ABI with a frontend and GL queries, not a window.
#![cfg(all(feature = "gl", any(target_os = "macos", target_os = "linux")))]
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use retroflux_graphics::gl::{GlContext, GlFrame, glow};
use retroflux_libretro_export::{VideoGeometry, export_core, sys};
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, Emulator, FrameContext, Geometry, GlRequirements, GraphicsError,
    LoadConfig, LoadContent, Output, PixelFormat, Renderer, Renderers, Step, Video,
};

struct Machine {
    width: u32,
    fps: f64,
}
struct Draw;
const DISPLAY: Renderers<()> = Renderers::new()
    .with::<GlContext, Draw>()
    .or_pixels(PixelFormat::Rgb565);

#[derive(Debug, PartialEq)]
enum Event {
    Register,
    Work(bool),
    Update(u32),
    Updated,
    Pixels(u32),
    Create,
    Poll,
    Render(u32, bool),
    Refresh(usize, u32, u32, usize),
    Software,
    Destroy,
    Failed,
    Shutdown,
}
use Event::*;

thread_local! {
    static LOG: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static REQUEST: Cell<Option<sys::retro_hw_render_callback>> = const { Cell::new(None) };
    static REJECT: Cell<bool> = const { Cell::new(false) };
    static PREFERRED: Cell<u32> = const { Cell::new(0) };
    static FBO: Cell<usize> = const { Cell::new(0) };
    static FAIL_CREATE: Cell<bool> = const { Cell::new(false) };
    static FAIL_STEP: Cell<bool> = const { Cell::new(false) };
    static REPEAT: Cell<bool> = const { Cell::new(false) };
    static CHANGE: Cell<Option<f64>> = const { Cell::new(None) };
    static WRONG_THREAD: Cell<bool> = const { Cell::new(false) };
    static DECLINE: Cell<bool> = const { Cell::new(false) };
    static REENTER: Cell<bool> = const { Cell::new(false) };
}
fn log(event: Event) {
    LOG.with_borrow_mut(|log| log.push(event));
}

impl Renderer<GlContext, ()> for Draw {
    const REQUIREMENTS: GlRequirements = GlRequirements::core(3, 3);
    fn create(_: &GlContext) -> Result<Self, GraphicsError> {
        log(Create);
        if FAIL_CREATE.get() {
            return Err("creation failed".into());
        }
        Ok(Self)
    }
    fn render(&mut self, frame: GlFrame<'_>, _: &()) -> Result<(), GraphicsError> {
        log(Render(
            frame.framebuffer().unwrap().0.get(),
            frame.invalidated(),
        ));
        Ok(())
    }
    fn destroy(self, _: &GlContext) {
        log(Destroy);
    }
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "hardware",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const VIDEO: Video = DISPLAY.video();
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self { width: 2, fps: 60. })
    }
    fn wants_hardware(&self) -> bool {
        !DECLINE.get()
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: self.width,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: self.fps,
            sample_rate_hz: 48000.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if let Some(fps) = CHANGE.take() {
            let work = |frame: &mut FrameContext<'_>| {
                frame.with_renderer(&DISPLAY, |mut access| {
                    access
                        .get::<GlContext, Draw>()
                        .ok_or("missing GL renderer")?;
                    log(Work(access.invalidated()));
                    Ok(())
                })
            };
            work(frame)?;
            let next = Self {
                width: self.width + 1,
                fps,
            };
            if frame.configure(next.av_info()) {
                *self = next;
            }
            work(frame)?;
        }
        match frame.output() {
            Output::Pixels => frame.present_rgb565(&[0; 2], 2, 1, 2)?,
            Output::Hardware if REPEAT.get() && frame.repeat_frame() => (),
            Output::Hardware => frame.render(&DISPLAY, &())?,
        }
        if FAIL_STEP.get() {
            return Err("after render".into());
        }
        Ok(Step::Continue)
    }
}

export_core!(Machine, geometry = VideoGeometry::bounded(8, 4));

// SAFETY: these declarations link to the signature-checked macro exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_init();
    fn retro_deinit();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_unload_game();
    fn retro_run();
    fn retro_reset();
}

extern "system" fn get_string(_: u32) -> *const u8 {
    c"3.3".as_ptr().cast()
}
extern "system" fn get_string_i(_: u32, _: u32) -> *const u8 {
    ptr::null()
}
unsafe extern "system" fn get_integer(name: u32, value: *mut i32) {
    // SAFETY: glow issues only scalar queries during context creation.
    unsafe {
        value.write(if name == glow::CONTEXT_PROFILE_MASK {
            glow::CONTEXT_CORE_PROFILE_BIT as i32
        } else {
            0
        })
    };
}
unsafe extern "C" fn resolve(name: *const c_char) -> sys::retro_proc_address_t {
    // SAFETY: the exporter passes a terminated GL symbol name.
    let proc = match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"glGetString" => get_string as *const (),
        b"glGetStringi" => get_string_i as *const (),
        b"glGetIntegerv" => get_integer as *const (),
        _ => return None,
    };
    // SAFETY: the ABI erases signatures; glow restores each matching signature.
    Some(unsafe { std::mem::transmute::<*const (), unsafe extern "C" fn()>(proc) })
}
extern "C" fn framebuffer() -> usize {
    FBO.set(FBO.get() + 1);
    FBO.get()
}
extern "C" fn poll() {
    log(Poll);
    if REENTER.get() {
        // SAFETY: deliberately exercise the no-reentry guard, no driver calls.
        unsafe { REQUEST.get().unwrap().context_reset.unwrap()() };
    }
}
extern "C" fn refresh(data: *const c_void, width: u32, height: u32, pitch: usize) {
    if pitch == 0 {
        log(Refresh(data.addr(), width, height, pitch));
    } else {
        log(Software);
    }
}
unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    // SAFETY: each handled command receives the matching live in/out payload.
    unsafe {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => true,
            sys::RETRO_ENVIRONMENT_GET_CAN_DUPE => {
                data.cast::<bool>().write(true);
                true
            }
            sys::RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER => {
                if PREFERRED.get() != 0 {
                    data.cast::<u32>().write(PREFERRED.get());
                }
                false
            }
            sys::RETRO_ENVIRONMENT_SET_HW_RENDER => {
                log(Register);
                if REJECT.get() {
                    return false;
                }
                let request = &mut *data.cast::<sys::retro_hw_render_callback>();
                request.get_current_framebuffer = Some(framebuffer);
                request.get_proc_address = Some(resolve);
                REQUEST.set(Some(*request));
                true
            }
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO | sys::RETRO_ENVIRONMENT_SET_GEOMETRY => {
                log(Update(command));
                let request = REQUEST.get().unwrap();
                if WRONG_THREAD.get() {
                    let reset = request.context_reset.unwrap();
                    std::thread::spawn(move || reset()).join().unwrap();
                    log(Updated);
                    return true;
                }
                request.context_destroy.unwrap()();
                request.context_reset.unwrap()();
                log(Updated);
                !REJECT.get()
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => {
                log(Pixels(data.cast::<u32>().read()));
                true
            }
            sys::RETROFLUX_ENVIRONMENT_STEP_FAILED => {
                log(Failed);
                true
            }
            sys::RETRO_ENVIRONMENT_SHUTDOWN => {
                log(Shutdown);
                true
            }
            _ => false,
        }
    }
}

fn start() {
    REQUEST.set(None);
    // SAFETY: single owner and static callbacks, no content required.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_video_refresh(Some(refresh));
        retro_init();
        assert!(retro_load_game(ptr::null()));
    }
}

#[test]
fn negotiation_generation_and_commit_through_foreign_callbacks() {
    let fresh = || Refresh(usize::MAX, 2, 1, 0);
    // SAFETY: one owner, explicit mock GL lifetime and static callbacks. The
    // guard probes intentionally make rejected calls without any payload.
    unsafe {
        PREFERRED.set(sys::RETRO_HW_CONTEXT_VULKAN);
        start();
        retro_run();
        assert_eq!(
            LOG.take(),
            [Pixels(sys::RETRO_PIXEL_FORMAT_RGB565), Poll, Software]
        );
        retro_unload_game();
        retro_deinit();

        // A core that declines hardware never asks for a context.
        PREFERRED.set(sys::RETRO_HW_CONTEXT_OPENGL_CORE);
        DECLINE.set(true);
        start();
        retro_run();
        assert_eq!(
            LOG.take(),
            [Pixels(sys::RETRO_PIXEL_FORMAT_RGB565), Poll, Software]
        );
        retro_unload_game();
        retro_deinit();
        DECLINE.set(false);

        REJECT.set(true);
        start();
        retro_run();
        assert_eq!(
            LOG.take(),
            [
                Register,
                Pixels(sys::RETRO_PIXEL_FORMAT_RGB565),
                Poll,
                Software
            ]
        );
        retro_unload_game();
        retro_deinit();
        REJECT.set(false);

        PREFERRED.set(0);
        start();
        let request = REQUEST.get().unwrap();
        assert_eq!(request.context_type, sys::RETRO_HW_CONTEXT_OPENGL_CORE);
        assert_eq!((request.version_major, request.version_minor), (3, 3));
        assert!(request.bottom_left_origin);
        let reset = request.context_reset.unwrap();
        let destroy = request.context_destroy.unwrap();
        assert_eq!(LOG.take(), [Register]);
        reset();
        retro_run();
        retro_run();
        REPEAT.set(true);
        retro_run();
        assert_eq!(
            LOG.take(),
            [
                Create,
                Poll,
                Render(1, true),
                fresh(),
                Poll,
                Render(2, false),
                fresh(),
                Poll,
                Refresh(0, 2, 1, 0)
            ]
        );
        retro_reset();
        retro_run();
        reset(); // loss, not destruction
        retro_run();
        assert_eq!(
            LOG.take(),
            [
                Poll,
                Render(3, true),
                fresh(),
                Create,
                Poll,
                Render(4, true),
                fresh()
            ]
        );
        destroy();
        reset();
        retro_unload_game();
        destroy();
        destroy();
        retro_deinit();
        assert_eq!(LOG.take(), [Destroy, Create, Destroy]);

        start();
        retro_run(); // negotiated, not attached; never fall back
        assert_eq!(LOG.take(), [Register, Failed, Shutdown]);
        retro_unload_game();
        retro_deinit();

        // Back-to-back lost contexts may reuse names. Even if the final
        // replacement fails, no earlier renderer can receive destroy.
        start();
        reset();
        reset();
        FAIL_CREATE.set(true);
        reset();
        destroy();
        retro_run();
        retro_unload_game();
        retro_deinit();
        assert_eq!(
            LOG.take(),
            [Register, Create, Create, Create, Failed, Shutdown]
        );
        FAIL_CREATE.set(false);

        start();
        FAIL_CREATE.set(true);
        reset();
        assert_eq!(LOG.take(), [Register, Create]);
        retro_run();
        retro_run();
        destroy();
        assert_eq!(LOG.take(), [Failed, Shutdown]);
        retro_unload_game();
        retro_deinit();
        FAIL_CREATE.set(false);

        start();
        reset();
        FAIL_STEP.set(true);
        retro_run();
        destroy();
        assert_eq!(
            LOG.take(),
            [
                Register,
                Create,
                Poll,
                Render(5, true),
                Failed,
                Shutdown,
                Destroy
            ]
        );
        retro_unload_game();
        retro_deinit();
        FAIL_STEP.set(false);

        start();
        reset();
        REENTER.set(true);
        retro_run();
        destroy();
        assert_eq!(LOG.take(), [Register, Create, Poll, Failed, Shutdown]);
        retro_unload_game();
        retro_deinit();
        REENTER.set(false);

        start();
        reset();
        retro_run();
        assert_eq!(
            LOG.take(),
            [Register, Create, Poll, Render(6, true), fresh()]
        );
        // Repeat stays enabled throughout. Even a rejected mode change can
        // retire the old picture, independently of SDK mode invalidation.
        for (reject, command, width, target, first_visit) in [
            (false, sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO, 3, 7, true),
            (false, sys::RETRO_ENVIRONMENT_SET_GEOMETRY, 4, 8, false),
            (true, sys::RETRO_ENVIRONMENT_SET_GEOMETRY, 4, 9, false),
        ] {
            REJECT.set(reject);
            CHANGE.set(Some(59.));
            retro_run();
            assert_eq!(
                LOG.take(),
                [
                    Poll,
                    Work(first_visit),
                    Update(command),
                    Destroy,
                    Create,
                    Updated,
                    Work(true)
                ]
            );
            retro_run();
            retro_run();
            assert_eq!(
                LOG.take(),
                [
                    Poll,
                    Render(target, true),
                    Refresh(usize::MAX, width, 1, 0),
                    Poll,
                    Refresh(0, width, 1, 0)
                ]
            );
        }
        destroy();
        retro_unload_game();
        retro_deinit();
        assert_eq!(LOG.take(), [Destroy]);
        REJECT.set(false);

        start();
        reset();
        CHANGE.set(Some(59.));
        WRONG_THREAD.set(true);
        retro_run();
        destroy(); // The rejected reset revoked the old handles.
        assert_eq!(
            LOG.take(),
            [
                Register,
                Create,
                Poll,
                Work(true),
                Update(sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO),
                Updated,
                Failed,
                Shutdown
            ]
        );
        retro_unload_game();
        retro_deinit();
        WRONG_THREAD.set(false);

        start();
        std::thread::spawn(move || reset()).join().unwrap();
        retro_run();
        assert_eq!(LOG.take(), [Register, Failed, Shutdown]);
        retro_unload_game();
        retro_deinit();
    }
}
