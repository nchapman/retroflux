//! Offscreen hardware contexts for Linux. The core owns GL state, not the window.

use std::ffi::{CStr, c_void};
use std::sync::LazyLock;

use glow::HasContext;
use khronos_egl as egl;
use retroflux_libretro_sys::*;

use super::{HardwareApi, callbacks, vulkan::Vulkan};
use crate::CoreError;

#[cfg(feature = "gpu")]
mod interop;
#[cfg(feature = "gpu")]
mod transfer;

// Like the native cores, keep the dynamically loaded driver mapped. EGL displays
// are shared by platform, not owned by a session: don't terminate another user's
// display. Each session owns and destroys its own unshared context.
static EGL: LazyLock<Result<egl::DynamicInstance, String>> = LazyLock::new(|| {
    // SAFETY: Use the system EGL 1.5 ABI and its standard Linux SONAME.
    unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required_from_filename("libEGL.so.1") }
        .map_err(|e| e.to_string())
});

pub(super) enum Hardware {
    Gl(Box<Gl>),
    Vulkan {
        backend: Box<Vulkan>,
        request: retro_hw_render_callback,
        ready: bool,
    },
}

pub(super) struct Gl {
    egl: &'static egl::DynamicInstance,
    display: egl::Display,
    context: egl::Context,
    request: retro_hw_render_callback,
    target: Option<Box<Target>>,
    #[cfg(feature = "gpu")]
    transfer: Option<transfer::Transfer>,
}

struct Target {
    gl: glow::Context,
    framebuffer: glow::Framebuffer,
    width: u32,
    height: u32,
}

/// `data` follows the in/out contract for SET_HW_RENDER.
pub(super) unsafe fn negotiate(
    slot: &mut Option<Hardware>,
    api: HardwareApi,
    data: *mut c_void,
) -> bool {
    let descriptor = data.cast::<retro_hw_render_callback>();
    // SAFETY: A non-null descriptor has initialized input fields. The two
    // frontend output slots may be uninitialized; never read them as pointers.
    let request = unsafe {
        if descriptor.is_null() || (*descriptor).context_reset.is_none() {
            return false;
        }
        let mut copy = std::mem::MaybeUninit::uninit();
        descriptor.copy_to_nonoverlapping(copy.as_mut_ptr(), 1);
        let ptr = copy.as_mut_ptr();
        (&raw mut (*ptr).get_current_framebuffer).write(Some(callbacks::framebuffer));
        (&raw mut (*ptr).get_proc_address).write(Some(callbacks::proc_address));
        copy.assume_init()
    };
    let result = match request.context_type {
        RETRO_HW_CONTEXT_OPENGL_CORE if api != HardwareApi::Vulkan => {
            Gl::create(request).map(|gl| Hardware::Gl(Box::new(gl)))
        }
        RETRO_HW_CONTEXT_VULKAN if api != HardwareApi::GlCore => {
            Vulkan::new().map(|v| Hardware::Vulkan {
                backend: Box::new(v),
                request,
                ready: false,
            })
        }
        _ => return false,
    };
    match result {
        Ok(hw) => {
            *slot = Some(hw);
            // SAFETY: Only return the completed descriptor on success.
            unsafe { descriptor.write(request) };
            true
        }
        Err(error) => {
            eprintln!("Hardware context unavailable: {error}");
            false
        }
    }
}

// Scope the API selection and context to each call into the core. In particular,
// don't leave a context current when the owner thread returns to the UI.
pub(super) struct Current {
    egl: &'static egl::DynamicInstance,
    display: egl::Display,
    previous_api: egl::Enum,
}

impl Drop for Current {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.bind_api(self.previous_api);
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        #[cfg(feature = "gpu")]
        if self.transfer.is_some()
            && let Ok(_current) = self.bind()
        {
            self.disconnect();
        }
        // Destroying the context releases the remaining attachments.
        let _ = self.egl.destroy_context(self.display, self.context);
    }
}

impl Hardware {
    pub(super) unsafe fn interface(&self, data: *mut c_void) -> bool {
        match self {
            Self::Vulkan {
                backend,
                ready: true,
                ..
            } => {
                // SAFETY: The core supplied the interface output slot.
                unsafe { backend.interface(data) }
            }
            _ => false,
        }
    }

    pub(super) fn bind(&self) -> Result<Option<Current>, CoreError> {
        match self {
            Self::Gl(gl) => gl.bind().map(Some),
            Self::Vulkan { .. } => Ok(None),
        }
    }

    pub(super) fn fits(&self, width: u32, height: u32) -> bool {
        width > 0
            && height > 0
            && u64::from(width) * u64::from(height) <= 64 * 1024 * 1024
            && match self {
                Self::Gl(gl) => gl
                    .target
                    .as_ref()
                    .is_none_or(|t| width <= t.width && height <= t.height),
                Self::Vulkan { .. } => true,
            }
    }

    pub(super) fn prepare(
        &mut self,
        width: u32,
        height: u32,
        negotiation: super::vulkan::Negotiation,
    ) -> Result<unsafe extern "C" fn(), CoreError> {
        match self {
            Self::Gl(gl) => gl.prepare(width, height),
            Self::Vulkan {
                backend,
                request,
                ready,
            } => {
                backend.prepare(negotiation).map_err(CoreError::Hardware)?;
                *ready = true;
                Ok(request.context_reset.expect("checked on negotiation"))
            }
        }
    }

    pub(super) fn destroy_callback(&self) -> retro_hw_context_reset_t {
        match self {
            Self::Gl(gl) => gl.target.as_ref().and(gl.request.context_destroy),
            Self::Vulkan { request, ready, .. } => {
                ready.then_some(request.context_destroy).flatten()
            }
        }
    }

    pub(super) fn framebuffer(&self) -> usize {
        match self {
            Self::Gl(gl) => gl
                .target
                .as_ref()
                .map_or(0, |t| t.framebuffer.0.get() as usize),
            _ => 0,
        }
    }

    pub(super) fn proc_address(&self, symbol: &CStr) -> retro_proc_address_t {
        match self {
            Self::Gl(gl) => gl.proc_address(symbol),
            _ => None,
        }
    }

    pub(super) fn repeat(&self) -> Result<(), &'static str> {
        if let Self::Vulkan {
            backend,
            ready: true,
            ..
        } = self
        {
            backend.repeat()?;
        }
        Ok(())
    }

    pub(super) fn read(
        &self,
        width: u32,
        height: u32,
        pixels: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame dimensions");
        }
        let pitch = width as usize * 4;
        pixels.resize(pitch * height as usize, 0);
        let flip = match self {
            Self::Gl(gl) => {
                let target = gl.target.as_ref().ok_or("hardware frame before reset")?;
                if gl.egl.get_current_context() != Some(gl.context) {
                    return Err("invalid GL context");
                }
                target.read(width, height, pixels)?;
                gl.request.bottom_left_origin
            }
            Self::Vulkan {
                backend,
                request,
                ready: true,
            } => {
                backend.read(width, height, pixels)?;
                request.bottom_left_origin
            }
            _ => return Err("hardware frame before reset"),
        };
        if flip {
            let (top, bottom) = pixels.split_at_mut(height as usize / 2 * pitch);
            for (a, b) in top
                .chunks_exact_mut(pitch)
                .zip(bottom.rchunks_exact_mut(pitch))
            {
                a.swap_with_slice(b);
            }
        }
        Ok(())
    }
}

impl Gl {
    fn create(request: retro_hw_render_callback) -> Result<Self, String> {
        let egl = EGL.as_ref().map_err(Clone::clone)?;
        let extensions = egl
            .query_string(None, egl::EXTENSIONS)
            .map_err(|e| e.to_string())?;
        if !extensions
            .to_bytes()
            .split(|&b| b == b' ')
            .any(|s| s == b"EGL_MESA_platform_surfaceless")
        {
            return Err("missing EGL_MESA_platform_surfaceless".into());
        }
        const SURFACELESS_MESA: egl::Enum = 0x31dd;
        // SAFETY: The advertised platform specifies EGL_DEFAULT_DISPLAY and
        // an empty, terminated attribute list. No native window is borrowed.
        let display = unsafe {
            egl.get_platform_display(SURFACELESS_MESA, egl::DEFAULT_DISPLAY, &[egl::ATTRIB_NONE])
        }
        .map_err(|e| e.to_string())?;
        egl.initialize(display).map_err(|e| e.to_string())?;
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_BIT,
                    egl::NONE,
                ],
            )
            .map_err(|e| e.to_string())?
            .ok_or("no desktop GL config")?;
        let (major, minor) = (request.version_major, request.version_minor).max((3, 3));
        let attrs = [
            egl::CONTEXT_MAJOR_VERSION,
            i32::try_from(major).map_err(|_| "invalid major version")?,
            egl::CONTEXT_MINOR_VERSION,
            i32::try_from(minor).map_err(|_| "invalid minor version")?,
            egl::CONTEXT_OPENGL_PROFILE_MASK,
            egl::CONTEXT_OPENGL_CORE_PROFILE_BIT,
            egl::CONTEXT_OPENGL_DEBUG,
            i32::from(request.debug_context),
            egl::NONE,
        ];
        let previous = egl.query_api();
        egl.bind_api(egl::OPENGL_API).map_err(|e| e.to_string())?;
        let context = egl.create_context(display, config, None, &attrs);
        let _ = egl.bind_api(previous);
        Ok(Self {
            egl,
            display,
            context: context.map_err(|e| e.to_string())?,
            request,
            target: None,
            #[cfg(feature = "gpu")]
            transfer: None,
        })
    }

    pub(super) fn bind(&self) -> Result<Current, CoreError> {
        if self.egl.get_current_context().is_some() {
            return Err(CoreError::Hardware(
                "owner thread already has a current EGL context".into(),
            ));
        }
        let previous_api = self.egl.query_api();
        self.egl
            .bind_api(egl::OPENGL_API)
            .map_err(|e| CoreError::Hardware(e.to_string()))?;
        let current = Current {
            egl: self.egl,
            display: self.display,
            previous_api,
        };
        self.egl
            .make_current(self.display, None, None, Some(self.context))
            .map_err(|e| CoreError::Hardware(e.to_string()))?;
        Ok(current)
    }

    pub(super) fn prepare(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<unsafe extern "C" fn(), CoreError> {
        let _current = self.bind()?;
        // SAFETY: The session's desktop GL 3.3+ context is current. The EGL
        // dispatch table stays loaded for the lifetime of all GL calls.
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                self.egl
                    .get_proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const _)
            })
        };
        let target = Target::new(gl, width, height, self.request.depth, self.request.stencil)
            .map_err(CoreError::Hardware)?;
        self.target = Some(Box::new(target));
        Ok(self.request.context_reset.expect("checked on negotiation"))
    }

    pub(super) fn proc_address(&self, symbol: &CStr) -> retro_proc_address_t {
        let function = self.egl.get_proc_address(symbol.to_str().ok()?)?;
        // SAFETY: On Linux the system and C calling conventions are identical.
        // The core casts this opaque address to the GL symbol's actual signature.
        Some(unsafe {
            std::mem::transmute::<extern "system" fn(), unsafe extern "C" fn()>(function)
        })
    }
}

impl Target {
    fn new(
        gl: glow::Context,
        width: u32,
        height: u32,
        depth: bool,
        stencil: bool,
    ) -> Result<Self, String> {
        // SAFETY: Only called with our new current context and bounded AV size.
        // All framebuffer objects are session-local and live until context teardown.
        let framebuffer = unsafe {
            let limit = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE) as u32;
            if width > limit || height > limit {
                return Err(format!(
                    "{width}x{height} exceeds GL renderbuffer limit {limit}"
                ));
            }
            let framebuffer = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            let attach = |format, attachment| -> Result<(), String> {
                let buffer = gl.create_renderbuffer()?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(buffer));
                gl.renderbuffer_storage(glow::RENDERBUFFER, format, width as i32, height as i32);
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    attachment,
                    glow::RENDERBUFFER,
                    Some(buffer),
                );
                Ok(())
            };
            attach(glow::RGBA8, glow::COLOR_ATTACHMENT0)?;
            if depth && stencil {
                attach(glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT)?;
            } else if depth {
                attach(glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)?;
            }
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("incomplete GL framebuffer".into());
            }
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            gl.viewport(0, 0, width as i32, height as i32);
            framebuffer
        };
        Ok(Self {
            gl,
            framebuffer,
            width,
            height,
        })
    }

    fn clear_errors(&self) -> Result<(), &'static str> {
        // GL errors are sticky. Ignore stale errors from the core, but
        // bound the drain in case the context itself was lost.
        for _ in 0..8 {
            // SAFETY: Both transfer paths have checked the current GL context.
            if unsafe { self.gl.get_error() } == glow::NO_ERROR {
                return Ok(());
            }
        }
        Err("persistent GL error before frame transfer")
    }

    fn read(&self, width: u32, height: u32, pixels: &mut [u8]) -> Result<(), &'static str> {
        self.clear_errors()?;
        let gl = &self.gl;
        // SAFETY: The context and dimensions were checked by read(). Unbind
        // any pixel pack buffer and override all relevant pack parameters so
        // the driver writes precisely width * height native XRGB words.
        unsafe {
            let fbo = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let pack = gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING);
            let fields = [
                glow::PACK_ALIGNMENT,
                glow::PACK_ROW_LENGTH,
                glow::PACK_SKIP_PIXELS,
                glow::PACK_SKIP_ROWS,
                glow::PACK_SWAP_BYTES,
            ];
            let saved = fields.map(|field| gl.get_parameter_i32(field));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            for (field, value) in fields.into_iter().zip([4, 0, 0, 0, 0]) {
                gl.pixel_store_i32(field, value);
            }
            let read = gl.get_parameter_i32(glow::READ_BUFFER);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::BGRA,
                glow::UNSIGNED_INT_8_8_8_8_REV,
                glow::PixelPackData::Slice(Some(pixels)),
            );
            gl.read_buffer(read as u32);
            for (field, value) in fields.into_iter().zip(saved) {
                gl.pixel_store_i32(field, value);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, pack);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, fbo);
            if gl.get_error() != glow::NO_ERROR {
                return Err("GL frame readback failed");
            }
        }
        Ok(())
    }
}
