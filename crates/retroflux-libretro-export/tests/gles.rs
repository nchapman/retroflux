//! Device-free frontend exercising GLES through the exported ABI.
#![cfg(all(feature = "gles", any(target_os = "macos", target_os = "linux")))]
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use retroflux_core::graphics::{
    GlesRequirements,
    GlesVersion::{self, *},
};
use retroflux_graphics::gles::{GlesContext, GlesFrame, glow};
use retroflux_libretro_export::{VideoGeometry, export_core, sys};
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, Emulator, FrameContext, Geometry, GraphicsError, LoadConfig,
    LoadContent, Output, PixelFormat, Renderer, Renderers, Step, Video,
};

struct Machine;
struct Draw<const TIER: u8>;
const DISPLAY: Renderers<()> = Renderers::new()
    .with::<GlesContext, Draw<20>>()
    .with::<GlesContext, Draw<32>>()
    .with::<GlesContext, Draw<30>>()
    .with::<GlesContext, Draw<31>>()
    .or_pixels(PixelFormat::Rgb565);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Request(u32, u32, u32, bool, bool, bool),
    Create(u8),
    Poll,
    Work31,
    Bind(u32, u32),
    Drawn(u8, u32, bool),
    Refresh(usize),
    Destroy,
    Shutdown,
}
use Event::*;
const ES2: Event = Request(sys::RETRO_HW_CONTEXT_OPENGLES2, 0, 0, true, true, false);
const ES3: Event = Request(sys::RETRO_HW_CONTEXT_OPENGLES3, 0, 0, false, false, true);
const ES31: Event = Request(
    sys::RETRO_HW_CONTEXT_OPENGLES_VERSION,
    3,
    1,
    true,
    false,
    true,
);
const ES32: Event = Request(
    sys::RETRO_HW_CONTEXT_OPENGLES_VERSION,
    3,
    2,
    false,
    false,
    true,
);

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static ACCEPT: Cell<Option<Event>> = const { Cell::new(None) };
    static CALLBACK: Cell<Option<sys::retro_hw_render_callback>> = const { Cell::new(None) };
    static PREFERENCE: Cell<(u32, bool)> = const { Cell::new((0, false)) };
    static VERSION: Cell<GlesVersion> = const { Cell::new(Es20) };
    static MISSING: Cell<bool> = const { Cell::new(false) };
    static NEXT: Cell<usize> = const { Cell::new(0) };
    static BOUND: Cell<u32> = const { Cell::new(0) };
    static COMPLETE: Cell<bool> = const { Cell::new(true) };
    static STENCIL: Cell<bool> = const { Cell::new(true) };
}
fn log(event: Event) {
    EVENTS.with_borrow_mut(|events| events.push(event));
}

impl<const TIER: u8> Renderer<GlesContext, ()> for Draw<TIER> {
    const REQUIREMENTS: GlesRequirements = GlesRequirements {
        version: match TIER {
            20 => Es20,
            30 => Es30,
            31 => Es31,
            32 => Es32,
            _ => unreachable!(),
        },
        depth: TIER == 31,
        stencil: TIER == 20,
        bottom_left: TIER != 20,
    };
    fn create(_: &GlesContext) -> Result<Self, GraphicsError> {
        log(Create(TIER));
        Ok(Self)
    }
    fn render(&mut self, frame: GlesFrame<'_>, _: &()) -> Result<(), GraphicsError> {
        log(Drawn(
            TIER,
            frame.framebuffer().map_or(0, |f| f.0.get()),
            frame.invalidated(),
        ));
        Ok(())
    }
    fn destroy(self, _: &GlesContext) {
        log(Destroy);
    }
}
impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "gles",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const VIDEO: Video = DISPLAY.video();
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self)
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 3,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if frame.output() == Output::Pixels {
            return Err("unexpected fallback".into());
        }
        frame.with_renderer(&DISPLAY, |mut access| {
            if access.get::<GlesContext, Draw<31>>().is_some() {
                log(Work31);
            }
            Ok(())
        })?;
        frame.render(&DISPLAY, &())?;
        Ok(Step::Continue)
    }
}
export_core!(Machine, geometry = VideoGeometry::bounded(3, 1));

// SAFETY: signatures match the generated exports.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_init();
    fn retro_deinit();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_unload_game();
    fn retro_run();
}
extern "system" fn string(name: u32) -> *const u8 {
    let version = match VERSION.get() {
        Es20 => c"OpenGL ES 2.0",
        Es30 => c"OpenGL ES 3.0",
        Es31 => c"OpenGL ES 3.1",
        Es32 => c"OpenGL ES 3.2",
    };
    (if name == glow::VERSION { version } else { c"" })
        .as_ptr()
        .cast()
}
extern "system" fn string_i(_: u32, _: u32) -> *const u8 {
    ptr::null()
}
unsafe extern "system" fn integer(name: u32, out: *mut i32) {
    let value = match name {
        glow::FRAMEBUFFER_BINDING => BOUND.get() as i32,
        glow::DEPTH_BITS => 24,
        glow::STENCIL_BITS if STENCIL.get() => 8,
        _ => 0,
    };
    // SAFETY: these queries have one scalar output.
    unsafe { out.write(value) };
}
extern "system" fn bind(target: u32, fbo: u32) {
    BOUND.set(fbo);
    log(Bind(target, fbo));
}
extern "system" fn status(target: u32) -> u32 {
    if COMPLETE.get() && (VERSION.get() != Es20 || target == glow::FRAMEBUFFER) {
        glow::FRAMEBUFFER_COMPLETE
    } else {
        glow::FRAMEBUFFER_INCOMPLETE_ATTACHMENT
    }
}
unsafe extern "system" fn attachment(target: u32, slot: u32, param: u32, out: *mut i32) {
    let present = BOUND.get() != 0
        && (VERSION.get() != Es20 || target == glow::FRAMEBUFFER)
        && param == glow::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE
        && (slot != glow::STENCIL_ATTACHMENT || STENCIL.get());
    // SAFETY: object type has one scalar output.
    unsafe {
        out.write(if present {
            glow::RENDERBUFFER as i32
        } else {
            0
        })
    };
}
unsafe extern "C" fn resolve(name: *const c_char) -> sys::retro_proc_address_t {
    // SAFETY: exporter supplies a terminated name.
    let proc = match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"glGetString" => string as *const (),
        b"glGetStringi" if VERSION.get() != Es20 => string_i as *const (),
        b"glGetIntegerv" => integer as *const (),
        b"glBindFramebuffer" => bind as *const (),
        b"glCheckFramebufferStatus" if !MISSING.get() => status as *const (),
        b"glGetFramebufferAttachmentParameteriv" => attachment as *const (),
        _ => return None,
    };
    // SAFETY: libretro erases GL signatures; glow restores them by name.
    Some(unsafe { std::mem::transmute::<*const (), unsafe extern "C" fn()>(proc) })
}
extern "C" fn framebuffer() -> usize {
    NEXT.replace(NEXT.get() + 1)
}
extern "C" fn poll() {
    log(Poll);
}
extern "C" fn refresh(data: *const c_void, _: u32, _: u32, _: usize) {
    log(Refresh(data.addr()));
}
unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    // SAFETY: each command supplies the corresponding live payload.
    unsafe {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME
            | sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT => true,
            sys::RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER => {
                let (tag, flexible) = PREFERENCE.get();
                if tag != 0 {
                    data.cast::<u32>().write(tag);
                }
                flexible
            }
            sys::RETRO_ENVIRONMENT_SET_HW_RENDER => {
                let r = &mut *data.cast::<sys::retro_hw_render_callback>();
                let event = Request(
                    r.context_type,
                    r.version_major,
                    r.version_minor,
                    r.depth,
                    r.stencil,
                    r.bottom_left_origin,
                );
                let accepted = ACCEPT.get() == Some(event);
                log(event);
                if accepted {
                    r.get_current_framebuffer = Some(framebuffer);
                    r.get_proc_address = Some(resolve);
                    CALLBACK.set(Some(*r));
                }
                accepted
            }
            sys::RETRO_ENVIRONMENT_SHUTDOWN => {
                log(Shutdown);
                true
            }
            _ => false,
        }
    }
}
fn load(preference: (u32, bool), accept: Option<Event>) {
    PREFERENCE.set(preference);
    ACCEPT.set(accept);
    CALLBACK.set(None);
    NEXT.set(0);
    // SAFETY: one owner, static callbacks, no content.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_video_refresh(Some(refresh));
        retro_init();
        assert!(retro_load_game(ptr::null()));
    }
}
fn unload() {
    // SAFETY: frontend may retire the live context after unloading content.
    unsafe {
        retro_unload_game();
        if let Some(r) = CALLBACK.take() {
            r.context_destroy.unwrap()();
        }
        retro_deinit();
    }
}

#[test]
fn gles_selection_reset_and_rotating_targets() {
    let explicit = sys::RETRO_HW_CONTEXT_OPENGLES_VERSION;
    for (preference, expected) in [
        ((0, false), vec![ES2, ES32, ES3, ES31]),
        ((explicit, true), vec![ES32, ES31, ES2, ES3]),
        ((explicit, false), vec![ES32, ES31]),
        ((sys::RETRO_HW_CONTEXT_VULKAN, false), vec![]),
        (
            (sys::RETRO_HW_CONTEXT_OPENGL_CORE, false),
            vec![ES2, ES32, ES3, ES31],
        ),
        (
            (sys::RETRO_HW_CONTEXT_OPENGL_CORE, true),
            vec![ES2, ES32, ES3, ES31],
        ),
    ] {
        load(preference, None);
        unload();
        assert_eq!(EVENTS.take(), expected);
    }
    // SAFETY: all callbacks run synchronously on the registering thread with mock GL.
    unsafe {
        load((explicit, true), Some(ES31));
        VERSION.set(Es32);
        let reset = || CALLBACK.get().unwrap().context_reset.unwrap()();
        reset();
        retro_run();
        reset(); // loss, not controlled destruction
        retro_run();
        unload();
        assert_eq!(
            EVENTS.take(),
            [
                ES32,
                ES31,
                Create(31),
                Poll,
                Work31,
                Bind(glow::DRAW_FRAMEBUFFER, 0),
                Drawn(31, 0, true),
                Refresh(usize::MAX),
                Create(31),
                Poll,
                Work31,
                Bind(glow::DRAW_FRAMEBUFFER, 1),
                Drawn(31, 1, true),
                Refresh(usize::MAX),
                Destroy
            ]
        );

        VERSION.set(Es30);
        load((explicit, true), Some(ES31));
        reset();
        retro_run();
        retro_run();
        unload();
        assert_eq!(EVENTS.take(), [ES32, ES31, Shutdown]);

        VERSION.set(Es20);
        load((sys::RETRO_HW_CONTEXT_OPENGL, false), Some(ES2));
        reset();
        MISSING.set(true);
        reset(); // dispatch must be reloaded even after a successful generation
        retro_run();
        unload();
        assert_eq!(EVENTS.take(), [ES2, Create(20), Shutdown]);
        MISSING.set(false);

        load((0, false), Some(ES2));
        reset();
        retro_run();
        retro_run();
        assert_eq!(
            EVENTS.take(),
            [
                ES2,
                Create(20),
                Poll,
                Bind(glow::FRAMEBUFFER, 0),
                Drawn(20, 0, true),
                Refresh(usize::MAX),
                Poll,
                Bind(glow::FRAMEBUFFER, 1),
                Drawn(20, 1, false),
                Refresh(usize::MAX)
            ]
        );
        STENCIL.set(false);
        retro_run();
        retro_run();
        unload();
        assert_eq!(
            EVENTS.take(),
            [Poll, Bind(glow::FRAMEBUFFER, 2), Shutdown, Destroy]
        );

        load((0, false), Some(ES2));
        reset();
        retro_run();
        unload();
        assert_eq!(
            EVENTS.take(),
            [
                ES2,
                Create(20),
                Poll,
                Bind(glow::FRAMEBUFFER, 0),
                Shutdown,
                Destroy
            ]
        );

        VERSION.set(Es30);
        COMPLETE.set(false);
        load((sys::RETRO_HW_CONTEXT_OPENGLES3, false), Some(ES3));
        reset();
        retro_run();
        unload();
        assert_eq!(
            EVENTS.take(),
            [
                ES3,
                Create(30),
                Poll,
                Bind(glow::DRAW_FRAMEBUFFER, 0),
                Shutdown,
                Destroy
            ]
        );
    }
}
