//! The window owns the share group and display textures. Only the dedicated
//! core context changes state here; no window surface crosses threads.
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::sync::{Arc, LazyLock};

use glow::HasContext;
use khronos_egl as egl;
use libloading::Library;
use retroflux_libretro_sys::{retro_hw_render_callback, retro_proc_address_t};
use retroflux_video::GlesFrame;

use super::{EGL, Gl, Hardware, Target};

// EGL 1.4 only guarantees eglGetProcAddress for extension functions.
static GLES: LazyLock<Result<Library, String>> = LazyLock::new(|| {
    // SAFETY: System GLES 2 ABI. Keep all returned entry points mapped.
    unsafe { Library::new("libGLESv2.so.2") }.map_err(|e| e.to_string())
});

/// EGL share group and four presentation textures, supplied by the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlesOutput {
    display: usize,
    context: usize,
    textures: [NonZeroU32; 4],
}

impl GlesOutput {
    /// Capture the current GLES window for use with one worker at a time.
    ///
    /// # Safety
    /// Keep the EGL display, context and four distinct, initialized 2D textures
    /// alive through all uses of this output (including copies). Finish creating
    /// them before launch. Do not modify the textures or sample them outside a
    /// published frame lease; finish drawing before releasing each lease. Join
    /// the worker and retire its frames before reusing the pool or closing SDL.
    pub unsafe fn current(textures: [NonZeroU32; 4]) -> Result<Self, String> {
        let egl = EGL.as_ref().map_err(Clone::clone)?;
        if egl.query_api() != egl::OPENGL_ES_API {
            return Err("window is not using EGL GLES".into());
        }
        let display = egl.get_current_display().ok_or("no current EGL display")?;
        let context = egl.get_current_context().ok_or("no current EGL context")?;
        Ok(Self {
            display: display.as_ptr() as usize,
            context: context.as_ptr() as usize,
            textures,
        })
    }

    pub(super) fn create(self, request: retro_hw_render_callback) -> Result<Gl, String> {
        let egl = EGL.as_ref().map_err(Clone::clone)?;
        let library = GLES.as_ref().map_err(Clone::clone)?;
        // SAFETY: current() requires the window owner to retain these handles
        // until the worker exits. We share with, never bind, the window context.
        let (display, share) = unsafe {
            (
                egl::Display::from_ptr(self.display as _),
                egl::Context::from_ptr(self.context as _),
            )
        };
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_ES2_BIT,
                    egl::NONE,
                ],
            )
            .map_err(|e| e.to_string())?
            .ok_or("no GLES 2 pbuffer config")?;
        let pbuffer = egl
            .create_pbuffer_surface(display, config, &[egl::WIDTH, 1, egl::HEIGHT, 1, egl::NONE])
            .map_err(|e| e.to_string())?;
        let api = egl.query_api();
        let context = egl.bind_api(egl::OPENGL_ES_API).and_then(|()| {
            egl.create_context(
                display,
                config,
                Some(share),
                &[egl::CONTEXT_CLIENT_VERSION, 2, egl::NONE],
            )
        });
        let _ = egl.bind_api(api);
        let context = context.map_err(|e| {
            let _ = egl.destroy_surface(display, pbuffer);
            format!("cannot share GLES 2 context: {e}")
        })?;
        Ok(Gl {
            egl,
            display,
            context,
            request,
            gles: Some(Surface {
                library,
                pbuffer,
                slots: self.textures.map(|id| (Arc::new(id), (0, 0))),
            }),
            target: None,
            #[cfg(feature = "gpu")]
            transfer: None,
            #[cfg(feature = "gpu")]
            native: None,
        })
    }
}

pub(super) struct Surface {
    library: &'static Library,
    pub(super) pbuffer: egl::Surface,
    // Visible, waiting, and latest (multiple callbacks per step) may all
    // differ. The fourth slot remains writable even with a stalled display.
    slots: [(Arc<NonZeroU32>, (u32, u32)); 4],
}

impl Surface {
    pub(super) fn symbol(&self, symbol: &CStr) -> retro_proc_address_t {
        // SAFETY: Return only an opaque pointer, never invoke it here. The
        // caller casts a GLES entry point to its actual function signature.
        unsafe {
            self.library
                .get::<retro_proc_address_t>(symbol.to_bytes_with_nul())
                .ok()
                .and_then(|p| *p)
        }
    }

    fn copy(
        &mut self,
        target: &Target,
        size: (u32, u32),
        bottom_left: bool,
    ) -> Result<GlesFrame, &'static str> {
        let (texture, previous) = self
            .slots
            .iter_mut()
            .find_map(|slot| {
                Arc::get_mut(&mut slot.0)?;
                Some(slot)
            })
            .ok_or("all GLES frame leases retained")?;
        target.clear_errors()?;
        let gl = &target.gl;
        let (w, h) = (size.0 as i32, size.1 as i32);
        // SAFETY: The validated rectangle fits the current core FBO. The
        // texture is exclusively writable and belongs to this share group.
        // Keep the core's FBO stable and restore both affected bindings.
        unsafe {
            let fbo = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let bound = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.framebuffer));
            gl.bind_texture(glow::TEXTURE_2D, Some(glow::NativeTexture(**texture)));
            if *previous == size {
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
            } else {
                gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, 0, 0, w, h, 0);
            }
            gl.bind_texture(glow::TEXTURE_2D, bound);
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            // GLES 2 has no core sync objects. Flush alone cannot guarantee
            // completion before the window rebinds the shared texture.
            gl.finish();
            if gl.get_error() != glow::NO_ERROR {
                *previous = (0, 0);
                return Err("GLES frame copy failed");
            }
            *previous = size;
        }
        Ok(GlesFrame {
            texture: texture.clone(),
            size,
            bottom_left,
        })
    }
}

impl Hardware {
    pub(in crate::loader) fn gles_frame(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Option<GlesFrame>, &'static str> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame dimensions");
        }
        let Self::Gl(gl) = self else { return Ok(None) };
        let Some(surface) = &mut gl.gles else {
            return Ok(None);
        };
        if gl.egl.get_current_context() != Some(gl.context) {
            return Err("invalid GLES context");
        }
        let target = gl.target.as_ref().ok_or("hardware frame before reset")?;
        surface
            .copy(target, (width, height), gl.request.bottom_left_origin)
            .map(Some)
    }
}
