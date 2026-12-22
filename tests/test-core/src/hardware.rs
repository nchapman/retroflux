//! Independent subset of retro_hw_render_callback in the pinned libretro.h.
use std::ffi::c_char;
use std::mem::transmute;

use super::{Core, INPUT, POLL, VIDEO, trace};

const SET_HW_RENDER: u32 = 14;
const SET_FASTFORWARDING_OVERRIDE: u32 = 64;
const GLES2: u32 = 2;
const OPENGL_CORE: u32 = 3;
const D3D11: u32 = 7;
type Proc = unsafe extern "C" fn();

#[repr(C)]
#[derive(Default)]
pub struct Render {
    context_type: u32,
    context_reset: Option<extern "C" fn()>,
    get_current_framebuffer: Option<extern "C" fn() -> usize>,
    get_proc_address: Option<extern "C" fn(*const c_char) -> Option<Proc>>,
    depth: bool,
    stencil: bool,
    bottom_left_origin: bool,
    version_major: u32,
    version_minor: u32,
    cache_context: bool,
    context_destroy: Option<extern "C" fn()>,
    debug_context: bool,
}

extern "C" fn reset() {
    trace("context_reset");
}

extern "C" fn destroy() {
    trace("context_destroy");
}

impl Core {
    fn fast_forward(&self, notification: bool) {
        #[repr(C)]
        struct Override {
            ratio: f32,
            fast_forward: bool,
            notification: bool,
            inhibit_toggle: bool,
        }
        let mut request = Override {
            ratio: 2.0,
            fast_forward: true,
            notification,
            inhibit_toggle: false,
        };
        assert!(self.request(SET_FASTFORWARDING_OVERRIDE, &mut request));
    }

    pub fn request_render(&mut self) -> bool {
        let gl = matches!(
            self.scenario.as_str(),
            "gl-core" | "gl-core-43" | "off-thread-load"
        );
        let es = self.scenario == "gles2";
        if es {
            self.fast_forward(true);
            let mut preferred = 0u32;
            let alternatives = self.request(56, &mut preferred);
            trace(&format!(
                "preferred={preferred} alternatives={alternatives}"
            ));
            if preferred != GLES2 || alternatives {
                return false;
            }
        }
        let mut render = Render {
            context_type: if es {
                GLES2
            } else if gl {
                OPENGL_CORE
            } else {
                D3D11
            },
            context_reset: Some(reset),
            context_destroy: Some(destroy),
            depth: true,
            stencil: true,
            bottom_left_origin: true,
            version_major: match self.scenario.as_str() {
                "gles2" => 0,
                "gl-core-43" => 4,
                _ => 3,
            },
            version_minor: if es { 0 } else { 3 },
            ..Render::default()
        };
        let accepted = self.request(SET_HW_RENDER, &mut render);
        trace(&format!("accepted={accepted}"));
        self.render = render;
        accepted == (gl || es)
    }

    pub fn hardware_frame(&mut self) {
        if self.scenario == "gles2" && self.frame == 0 {
            // Hide the indicator without changing speed before repeating the first image.
            self.fast_forward(false);
        }
        if self.scenario == "gles2" && matches!(self.frame, 1 | 2) {
            // Hold each image until the handheld host acknowledges it with A down, then up.
            POLL.get().unwrap()();
            let pressed = INPUT.get().unwrap()(0, 1, 0, 8) != 0;
            let gles = self.frame == 1;
            if pressed != gles {
                VIDEO.get().unwrap()(std::ptr::null(), 2, 2, 0);
                trace(if gles {
                    "repeat GLES"
                } else {
                    "repeat software"
                });
                return;
            }
            if gles {
                // Top-down 0RGB1555: yellow above cyan, with row padding.
                let pixels = [0x7fe0u16, 0x7fe0, 0, 0x03ff, 0x03ff, 0];
                VIDEO.get().unwrap()(pixels.as_ptr().cast(), 2, 2, 6);
                self.frame += 1;
                return;
            }
        } else if self.frame == 1 {
            // Flycast repeats its first hardware frame without GET_CAN_DUPE.
            VIDEO.get().unwrap()(std::ptr::null(), 2, 2, 0);
            self.frame += 1;
            return;
        }
        if matches!(self.scenario.as_str(), "gl-core" | "gles2") {
            let fbo = self.render.get_current_framebuffer.unwrap()();
            assert_ne!(fbo, 0);
            let address = self.render.get_proc_address.unwrap();
            // SAFETY: Resolve each GL entry point with its shared GL / GLES signature
            // while the negotiated context is current on the owner thread.
            unsafe {
                let bind = transmute::<Proc, extern "system" fn(u32, u32)>(
                    address(c"glBindFramebuffer".as_ptr()).unwrap(),
                );
                let color = transmute::<Proc, extern "system" fn(f32, f32, f32, f32)>(
                    address(c"glClearColor".as_ptr()).unwrap(),
                );
                let clear = transmute::<Proc, extern "system" fn(u32)>(
                    address(c"glClear".as_ptr()).unwrap(),
                );
                let enable = transmute::<Proc, extern "system" fn(u32)>(
                    address(c"glEnable".as_ptr()).unwrap(),
                );
                let scissor = transmute::<Proc, extern "system" fn(i32, i32, i32, i32)>(
                    address(c"glScissor".as_ptr()).unwrap(),
                );
                bind(0x8d40, fbo.try_into().unwrap()); // GL_FRAMEBUFFER
                enable(0x0c11); // GL_SCISSOR_TEST
                scissor(0, 0, 2, 1);
                color(0.0, 1.0, 0.0, 1.0);
                clear(0x4000);
                scissor(0, 1, 2, 1);
                let red = if self.frame == 0 { 1.0 } else { 0.0 };
                color(red, 0.0, 1.0 - red, 1.0);
                clear(0x4000); // GL_COLOR_BUFFER_BIT
            }
        }
        // Also probe RETRO_HW_FRAME_BUFFER_VALID after rejected negotiation.
        VIDEO.get().unwrap()(usize::MAX as *const _, 2, 2, 0);
        self.frame += 1;
    }
}
