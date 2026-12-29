//! EGL GLES workers: offscreen readback or textures shared with a window.
//! No window surface crosses threads.
use std::ffi::{CStr, CString};
use std::num::NonZeroU32;
use std::sync::{Arc, LazyLock};

use glow::HasContext;
use khronos_egl as egl;
use libloading::Library;
use retroflux_core::graphics::{GlesRequirements, GlesVersion};
use retroflux_graphics::gles::GlesContext;
use retroflux_libretro_sys::{
    RETRO_HW_CONTEXT_OPENGLES_VERSION, RETRO_HW_CONTEXT_OPENGLES2, RETRO_HW_CONTEXT_OPENGLES3,
    retro_hw_render_callback, retro_proc_address_t,
};
use retroflux_video::{GlesFrame, GlesReady};

use super::{EGL, Egl, Gl, Hardware, HardwareApi, Target};

mod fence;
pub use fence::GlesFences;
mod readback;
#[cfg(test)]
mod tests;

pub(in crate::loader) fn kind(version: GlesVersion) -> u32 {
    match version {
        GlesVersion::Es20 => RETRO_HW_CONTEXT_OPENGLES2,
        GlesVersion::Es30 => RETRO_HW_CONTEXT_OPENGLES3,
        GlesVersion::Es31 | GlesVersion::Es32 => RETRO_HW_CONTEXT_OPENGLES_VERSION,
    }
}

pub(super) fn descriptor(req: GlesRequirements) -> retro_hw_render_callback {
    let (major, minor) = req.version.numbers();
    retro_hw_render_callback {
        context_type: kind(req.version),
        version_major: major.into(),
        version_minor: minor.into(),
        depth: req.depth || req.stencil,
        stencil: req.stencil,
        bottom_left_origin: req.bottom_left,
        context_reset: None,
        context_destroy: None,
        get_current_framebuffer: None,
        get_proc_address: None,
        cache_context: false,
        debug_context: false,
    }
}

fn minimum(request: &retro_hw_render_callback) -> Result<GlesVersion, String> {
    match request.context_type {
        RETRO_HW_CONTEXT_OPENGLES2 => Ok(GlesVersion::Es20),
        RETRO_HW_CONTEXT_OPENGLES3 => Ok(GlesVersion::Es30),
        RETRO_HW_CONTEXT_OPENGLES_VERSION => match (request.version_major, request.version_minor) {
            (2, 0) => Ok(GlesVersion::Es20),
            (3, 0) => Ok(GlesVersion::Es30),
            (3, 1) => Ok(GlesVersion::Es31),
            (3, 2) => Ok(GlesVersion::Es32),
            (major, minor) => Err(format!("unsupported GLES request {major}.{minor}")),
        },
        _ => Err("not a GLES request".into()),
    }
}

pub(super) fn negotiate(
    api: HardwareApi,
    mut request: retro_hw_render_callback,
) -> Result<Gl, String> {
    let version = minimum(&request)?;
    request.depth |= request.stencil;
    let (gl, _) = create(api, version, request)?;
    Ok(gl)
}

// EGL 1.4 only guarantees eglGetProcAddress for extension functions.
static GLES: LazyLock<Result<Library, String>> = LazyLock::new(|| {
    // SAFETY: System GLES 2 ABI. Keep all returned entry points mapped.
    unsafe { Library::new("libGLESv2.so.2") }.map_err(|e| e.to_string())
});

/// EGL share group and five presentation textures, supplied by the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlesOutput {
    display: usize,
    context: usize,
    textures: [NonZeroU32; 5],
}

/// A preference is a hint, not a commitment. Never run a core's stateful
/// negotiation hooks or touch its callback slots during a capability probe.
pub(in crate::loader) fn desktop_preference(
    reject_software: bool,
    #[cfg(feature = "gpu")] window: impl FnOnce() -> Option<crate::NativeWindow>,
) -> u32 {
    if super::Vulkan::for_request(reject_software)
        .and_then(|mut vk| vk.prepare(Default::default()))
        .is_ok()
    {
        return retroflux_libretro_sys::RETRO_HW_CONTEXT_VULKAN;
    }
    let desktop = retro_hw_render_callback {
        context_type: retroflux_libretro_sys::RETRO_HW_CONTEXT_OPENGL_CORE,
        version_major: 3,
        version_minor: 3,
        ..descriptor(GlesRequirements::new(GlesVersion::Es20))
    };
    if Gl::create(desktop)
        .and_then(|gl| gl.check_driver(reject_software))
        .is_ok()
    {
        return desktop.context_type;
    }
    without_headless_gl(
        reject_software,
        #[cfg(feature = "gpu")]
        desktop,
        #[cfg(feature = "gpu")]
        window().as_ref(),
    )
}

pub(super) fn without_headless_gl(
    reject_software: bool,
    #[cfg(feature = "gpu")] desktop: retro_hw_render_callback,
    #[cfg(feature = "gpu")] native: Option<&crate::NativeWindow>,
) -> u32 {
    // The Wayland platform can be available without MESA_platform_surfaceless.
    // Drop the probe (including its temporary surface) before actual negotiation.
    #[cfg(feature = "gpu")]
    if let Some(window) = native
        && super::native::create(desktop, window)
            .and_then(|gl| gl.check_driver(reject_software))
            .is_ok()
    {
        return desktop.context_type;
    }
    preference(HardwareApi::Auto, reject_software).0
}

/// Probe the actual worker context, not just the window version. The two
/// explicit minor versions share a wire tag; each request is still checked.
pub(in crate::loader) fn preference(api: HardwareApi, reject_software: bool) -> (u32, bool) {
    for version in [
        GlesVersion::Es32,
        GlesVersion::Es31,
        GlesVersion::Es30,
        GlesVersion::Es20,
    ] {
        let request = descriptor(GlesRequirements::new(version));
        if create(api, version, request).is_ok_and(|(_, context)| {
            !reject_software || context.acceleration() != retroflux_graphics::Acceleration::Software
        }) {
            return (kind(version), version != GlesVersion::Es20);
        }
    }
    (retroflux_libretro_sys::RETRO_HW_CONTEXT_NONE, false)
}

impl GlesOutput {
    /// Capture the current GLES window for use with one worker at a time.
    ///
    /// # Safety
    /// Keep the EGL display, context and five distinct, initialized 2D textures
    /// alive through all uses of this output (including copies). Finish creating
    /// them before launch. Do not modify the textures or sample them outside a
    /// published frame lease; finish drawing before releasing each lease. Join
    /// the worker and retire its frames before reusing the pool or closing SDL.
    pub unsafe fn current(textures: [NonZeroU32; 5]) -> Result<Self, String> {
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
}

fn pbuffer_config<C>(
    major: u8,
    mut choose: impl FnMut(egl::Int) -> Result<Option<C>, egl::Error>,
) -> Result<C, String> {
    // EGL 1.4 without KHR_create_context may not recognize the ES3 bit.
    // A compatible config is not proof of the tier: GlesContext checks GL_VERSION.
    if major == 3 {
        match choose(egl::OPENGL_ES3_BIT) {
            Ok(Some(config)) => return Ok(config),
            Ok(None) | Err(egl::Error::BadAttribute) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    choose(egl::OPENGL_ES2_BIT)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no matching GLES pbuffer config".into())
}

fn worker_context<C>(
    major: u8,
    minor: u8,
    mut create: impl FnMut(&[egl::Int]) -> Result<C, egl::Error>,
) -> Result<C, egl::Error> {
    let attrs = [
        egl::CONTEXT_MAJOR_VERSION,
        major.into(),
        egl::CONTEXT_MINOR_VERSION,
        minor.into(),
        egl::NONE,
    ];
    let legacy = [egl::CONTEXT_CLIENT_VERSION, major.into(), egl::NONE];
    if minor != 0 {
        match create(&attrs) {
            Err(egl::Error::BadAttribute | egl::Error::BadMatch) => {}
            result => return result,
        }
    }
    create(&legacy)
}

pub(super) fn create(
    api: HardwareApi,
    version: GlesVersion,
    request: retro_hw_render_callback,
) -> Result<(Gl, GlesContext), String> {
    let output = match api {
        HardwareApi::Auto | HardwareApi::OffscreenGles => None,
        HardwareApi::Gles(wanted) if wanted == version => None,
        HardwareApi::Gles2(output) if version == GlesVersion::Es20 => Some(output),
        HardwareApi::SharedGles(output) => Some(output),
        _ => return Err(format!("{version:?} not enabled for this host")),
    };
    let egl = EGL.as_ref().map_err(Clone::clone)?;
    let library = GLES.as_ref().map_err(Clone::clone)?;
    let (display, share) = if let Some(output) = output {
        // SAFETY: current() requires the window owner to retain these handles
        // until the worker exits. We share with, never bind, the window context.
        unsafe {
            (
                egl::Display::from_ptr(output.display as _),
                Some(egl::Context::from_ptr(output.context as _)),
            )
        }
    } else {
        let display = match Gl::headless_display() {
            // Like RetroArch 69a4f0e (gfx/common/egl_common.c), fall back to
            // eglGetDisplay on drivers without the platform display API.
            Err(_) if api == HardwareApi::OffscreenGles => {
                // SAFETY: EGL_DEFAULT_DISPLAY requires no native handle.
                let display = unsafe { egl.get_display(egl::DEFAULT_DISPLAY) }
                    .ok_or("no default EGL display")?;
                egl.initialize(display)
                    .map_err(|e| format!("cannot initialize default EGL display: {e}"))?;
                display
            }
            result => result?,
        };
        (display, None)
    };
    let (major, minor) = version.numbers();
    let config = pbuffer_config(major, |renderable| {
        egl.choose_first_config(
            display,
            &[
                egl::SURFACE_TYPE,
                egl::PBUFFER_BIT,
                egl::RENDERABLE_TYPE,
                renderable,
                egl::NONE,
            ],
        )
    })?;
    let pbuffer = egl
        .create_pbuffer_surface(display, config, &[egl::WIDTH, 1, egl::HEIGHT, 1, egl::NONE])
        .map_err(|e| e.to_string())?;
    let previous = egl.query_api();
    let context = egl.bind_api(egl::OPENGL_ES_API).and_then(|()| {
        worker_context(major, minor, |attrs| {
            egl.create_context(display, config, share, attrs)
        })
    });
    let _ = egl.bind_api(previous);
    let context = context.map_err(|e| {
        let _ = egl.destroy_surface(display, pbuffer);
        format!("cannot create GLES {major}.{minor} context: {e}")
    })?;
    let gl = Gl {
        egl,
        display,
        context,
        request,
        gles: Some(Surface {
            library,
            pbuffer,
            slots: output.map(|out| out.textures.map(|id| (Arc::new(id), (0, 0)))),
            fences: output.and_then(|_| GlesFences::new(egl, display)),
            previous: None,
        }),
        target: None,
        #[cfg(feature = "gpu")]
        transfer: None,
        #[cfg(feature = "gpu")]
        native: None,
    };
    // Verify before committing SET_HW_RENDER. A failed probe drops the current
    // guard first, then the candidate context, without touching host callbacks.
    let _current = gl.bind().map_err(|e| e.to_string())?;
    let loader = |name: &str| {
        let name = CString::new(name).expect("GLES symbol");
        gl.proc_address(&name)
            .map_or(std::ptr::null(), |f| f as *const _)
    };
    // SAFETY: The GLES library stays loaded, with this context current for
    // dispatch construction and each subsequent renderer hook.
    let context = unsafe { GlesContext::load(loader, GlesRequirements::new(version)) }
        .map_err(|e| e.to_string())?;
    let dispatch = context.gl();
    let actual = dispatch.version();
    if request.stencil
        && actual.major < 3
        && !dispatch
            .supported_extensions()
            .contains("GL_OES_packed_depth_stencil")
    {
        return Err("GLES 2 needs OES_packed_depth_stencil".into());
    }
    if let Some(out) = output
        && !out.textures.iter().all(|&id| {
            // SAFETY: Check names only, with the sharing context current.
            unsafe { dispatch.is_texture(glow::NativeTexture(id)) }
        })
    {
        return Err("GLES display textures not visible from worker".into());
    }
    if request.context_reset.is_some() {
        retroflux_core::log!("GLES {major}.{minor} requested, got {actual:?}");
    }
    Ok((gl, context))
}

type Slots = [(Arc<NonZeroU32>, (u32, u32)); 5];

pub(super) struct Surface {
    library: &'static Library,
    pub(super) pbuffer: egl::Surface,
    // Visible, waiting, latest (multiple callbacks per step) and the one that
    // the window may still be drawing can all differ. The fifth slot remains
    // writable even with a stalled display.
    slots: Option<Slots>,
    fences: Option<GlesFences>,
    // The copy before this one, so that the GPU stays at most a frame behind.
    previous: Option<Arc<dyn GlesReady>>,
}

impl Surface {
    pub(super) fn shared(&self) -> bool {
        self.slots.is_some()
    }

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
            .as_mut()
            .ok_or("no shared GLES textures")?
            .iter_mut()
            .find_map(|slot| {
                Arc::get_mut(&mut slot.0)?;
                Some(slot)
            })
            .ok_or("all GLES frame leases retained")?;
        if let Some(fence) = self.previous.take()
            && !fence.wait()
        {
            return Err("GPU stopped finishing frames");
        }
        target.clear_errors()?;
        let gl = &target.gl;
        let (w, h) = (size.0 as i32, size.1 as i32);
        // SAFETY: The validated rectangle fits the current core FBO. The
        // texture is exclusively writable and belongs to this share group.
        // Keep the core's FBO stable and restore both affected bindings.
        let ready = unsafe {
            let es3 = gl.version().major >= 3;
            let (binding, point) = if es3 {
                (glow::READ_FRAMEBUFFER_BINDING, glow::READ_FRAMEBUFFER)
            } else {
                (glow::FRAMEBUFFER_BINDING, glow::FRAMEBUFFER)
            };
            let fbo = gl.get_parameter_framebuffer(binding);
            let bound = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.bind_framebuffer(point, Some(target.framebuffer));
            let read = es3.then(|| gl.get_parameter_i32(glow::READ_BUFFER));
            if es3 {
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
            gl.bind_texture(glow::TEXTURE_2D, Some(glow::NativeTexture(**texture)));
            if *previous == size {
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
            } else {
                gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, 0, 0, w, h, 0);
            }
            gl.bind_texture(glow::TEXTURE_2D, bound);
            if let Some(read) = read {
                gl.read_buffer(read as u32);
            }
            gl.bind_framebuffer(point, fbo);
            // Flush alone cannot guarantee completion before the window rebinds
            // the shared texture. Let the window wait for a fence, so that the
            // core can go on, or finish here if the driver has none.
            let ready = self.fences.and_then(GlesFences::insert);
            if ready.is_some() {
                gl.flush();
            } else {
                gl.finish();
            }
            if !target.no_error()? {
                *previous = (0, 0);
                return Err("GLES frame copy failed");
            }
            *previous = size;
            ready
        };
        self.previous.clone_from(&ready);
        Ok(GlesFrame {
            texture: texture.clone(),
            size,
            bottom_left,
            ready,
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
        if !surface.shared() {
            return Ok(None);
        }
        if gl.egl.get_current_context() != Some(gl.context) {
            return Err("invalid GLES context");
        }
        let target = gl.target.as_ref().ok_or("hardware frame before reset")?;
        surface
            .copy(target, (width, height), gl.request.bottom_left_origin)
            .map(Some)
    }
}
