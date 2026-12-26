//! Hardware contexts for Linux and macOS. The core owns GL state, not the window.

use std::cell::Cell;
use std::ffi::{CStr, c_void};
#[cfg(target_os = "linux")]
use std::sync::LazyLock;

use glow::HasContext;
#[cfg(target_os = "linux")]
use khronos_egl as egl;
use retroflux_libretro_sys::*;

use super::vulkan::Vulkan;
use super::{HardwareApi, callbacks};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(target_os = "macos", feature = "gpu"))]
mod metal;
use crate::CoreError;
#[cfg(target_os = "macos")]
use macos::Current;

#[cfg(all(target_os = "linux", feature = "gles"))]
pub(crate) mod gles;
#[cfg(any(test, all(target_os = "linux", feature = "gpu")))]
mod interop;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod native;
#[cfg(any(feature = "gl", all(target_os = "linux", feature = "gles")))]
pub(super) mod offscreen;
#[cfg(test)]
pub(super) mod tests;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod transfer;

// Like the native cores, keep the dynamically loaded driver mapped. EGL displays
// are shared by platform, not owned by a session: don't terminate another user's
// display. Each session owns and destroys its own context.
#[cfg(target_os = "linux")]
type Egl = egl::DynamicInstance<egl::EGL1_4>;
#[cfg(target_os = "linux")]
static EGL: LazyLock<Result<Egl, String>> = LazyLock::new(|| {
    // SAFETY: Use the system EGL 1.4 ABI and its standard Linux SONAME.
    unsafe { Egl::load_required_from_filename("libEGL.so.1") }.map_err(|e| e.to_string())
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
    #[cfg(target_os = "macos")]
    context: macos::Context,
    #[cfg(target_os = "linux")]
    egl: &'static Egl,
    #[cfg(target_os = "linux")]
    display: egl::Display,
    #[cfg(target_os = "linux")]
    context: egl::Context,
    #[cfg(all(target_os = "linux", feature = "gles"))]
    gles: Option<gles::Surface>,
    request: retro_hw_render_callback,
    target: Option<Box<Target>>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    transfer: Option<transfer::Transfer>,
    #[cfg(all(target_os = "macos", feature = "gpu"))]
    transfer: Option<metal::Transfer>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    native: Option<native::Surface>,
}

// Optional desktop pixel-store state not exposed by glow.
const PACK_ROW_BYTES_APPLE: u32 = 0x8a15;
const PACK_INVERT_MESA: u32 = 0x8758;

struct Target {
    gl: glow::Context,
    lost: Cell<bool>,
    framebuffer: glow::Framebuffer,
    // Renderbuffers outlive the context in a GLES share group.
    attachments: Vec<glow::Renderbuffer>,
    pack_row_bytes: bool,
    pack_invert: bool,
    width: u32,
    height: u32,
}

/// `data` follows the in/out contract for SET_HW_RENDER.
pub(super) unsafe fn negotiate(
    slot: &mut Option<Hardware>,
    api: HardwareApi,
    reject_software_gpu: bool,
    data: *mut c_void,
    #[cfg(all(target_os = "linux", feature = "gpu"))] native: &mut Option<
        super::native::NativeWindow,
    >,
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
        #[cfg(all(target_os = "linux", feature = "gles"))]
        RETRO_HW_CONTEXT_OPENGLES2
        | RETRO_HW_CONTEXT_OPENGLES3
        | RETRO_HW_CONTEXT_OPENGLES_VERSION => gles::negotiate(api, request)
            .and_then(|gl| gl.check_driver(reject_software_gpu))
            .map(|gl| Hardware::Gl(Box::new(gl))),
        RETRO_HW_CONTEXT_OPENGL_CORE if matches!(api, HardwareApi::Auto | HardwareApi::GlCore) => {
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            let gl = match native {
                Some(window) => native::create(request, window).or_else(|error| {
                    eprintln!("Wayland GL unavailable: {error}; using offscreen GL");
                    *native = None;
                    Gl::create(request)
                }),
                None => Gl::create(request),
            };
            #[cfg(not(all(target_os = "linux", feature = "gpu")))]
            let gl = Gl::create(request);
            gl.and_then(|gl| gl.check_driver(reject_software_gpu))
                .map(|gl| Hardware::Gl(Box::new(gl)))
        }
        RETRO_HW_CONTEXT_VULKAN if api.allows_vulkan() => Vulkan::for_request(reject_software_gpu)
            .map(|v| Hardware::Vulkan {
                backend: Box::new(v),
                request,
                ready: false,
            }),
        _ => return false,
    };
    match result {
        Ok(hw) => {
            *slot = Some(hw);
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            match slot {
                Some(Hardware::Vulkan { backend, .. }) => {
                    if let Some(window) = native {
                        backend.set_native(window.clone());
                    }
                }
                Some(Hardware::Gl(gl)) if gl.native.is_none() => *native = None,
                _ => {}
            }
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
#[cfg(target_os = "linux")]
pub(super) struct Current {
    egl: &'static Egl,
    display: egl::Display,
    previous_api: egl::Enum,
}

#[cfg(target_os = "linux")]
impl Drop for Current {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.bind_api(self.previous_api);
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // Named attachments survive a shared context. Bind once for both
        // the display bridge and target, and never delete under a foreign GL.
        if self.target.is_some() && !self.lost() {
            match self.bind() {
                Ok(_current) => {
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    self.disconnect();
                    #[cfg(all(target_os = "macos", feature = "gpu"))]
                    if let (Some(transfer), Some(target)) = (&mut self.transfer, &self.target) {
                        transfer.clear(target);
                    }
                    if let Some(target) = self.target.take() {
                        // SAFETY: The target belongs to this current context.
                        unsafe { target.destroy() };
                    }
                }
                Err(error) => eprintln!(
                    "GL teardown: {error}; shared attachments retained until display shutdown"
                ),
            }
        }
        #[cfg(all(target_os = "linux", feature = "gles"))]
        if let Some(surface) = &self.gles {
            let _ = self.egl.destroy_surface(self.display, surface.pbuffer);
        }
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Some(native) = &self.native {
            let _ = self.egl.destroy_surface(self.display, native.surface);
        }
        #[cfg(target_os = "linux")]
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

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn invalidate_native(&mut self) {
        match self {
            Self::Gl(gl) => gl.invalidate_native(),
            Self::Vulkan { backend, .. } => backend.invalidate_native(),
        }
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn redraw_native(&mut self) -> Result<(), CoreError> {
        let _current = self.bind()?;
        match self {
            Self::Gl(gl) => gl.redraw_native(),
            Self::Vulkan { backend, .. } => backend.redraw_native(),
        }
        .map_err(CoreError::Hardware)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn capture_native(&mut self) -> Result<Option<super::native::Capture>, CoreError> {
        let _current = self.bind()?;
        match self {
            Self::Gl(gl) => gl.capture_native(),
            Self::Vulkan { backend, .. } => backend.capture_native(),
        }
        .map_err(CoreError::Hardware)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn present_native(
        &mut self,
        width: u32,
        height: u32,
        aspect: Option<f32>,
    ) -> Result<(), String> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame dimensions".into());
        }
        match self {
            Self::Gl(gl) => gl.present_native((width, height), aspect),
            Self::Vulkan {
                backend,
                request,
                ready: true,
            } => backend.present_native(width, height, request.bottom_left_origin, aspect),
            Self::Vulkan { .. } => Err("hardware frame before reset".into()),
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

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn drain(&self) -> Result<(), CoreError> {
        if let Self::Vulkan { backend, .. } = self {
            backend.drain().map_err(|e| CoreError::Hardware(e.into()))?;
        }
        Ok(())
    }

    pub(super) fn destroy_callback(&self) -> retro_hw_context_reset_t {
        match self {
            Self::Gl(gl) => gl
                .target
                .as_ref()
                .and_then(|t| t.destroy_callback(gl.request.context_destroy)),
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

    /// Keep timing sinks synchronous without staging or mapping an image.
    pub(super) fn finish_without_pixels(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(), &'static str> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame dimensions");
        }
        match self {
            Self::Gl(gl) => {
                let target = gl.read_target()?;
                target.clear_errors()?;
                // SAFETY: The owning context is current. Finish core rendering
                // before returning its target, as synchronous readback would.
                unsafe { target.gl.finish() };
                target
                    .no_error()?
                    .then_some(())
                    .ok_or("GL frame completion failed")
            }
            Self::Vulkan {
                backend,
                ready: true,
                ..
            } => backend.finish(width, height, None),
            _ => Err("hardware frame before reset"),
        }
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
                let target = gl.read_target()?;
                let flip = gl.request.bottom_left_origin;
                #[cfg(all(target_os = "linux", feature = "gles"))]
                if gl.embedded() {
                    target.read_gles(target.framebuffer, width, height, pixels)?;
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        let [r, g, b, _] = *pixel;
                        *pixel = u32::from_be_bytes([255, r, g, b]).to_ne_bytes();
                    }
                    if flip {
                        flip_rows(pixels, pitch);
                    }
                    return Ok(());
                }
                target.read(width, height, pixels, flip)?;
                flip && !target.pack_invert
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
            flip_rows(pixels, pitch);
        }
        Ok(())
    }
}

fn flip_rows(pixels: &mut [u8], pitch: usize) {
    let (top, bottom) = pixels.split_at_mut(pixels.len() / pitch / 2 * pitch);
    for (a, b) in top
        .chunks_exact_mut(pitch)
        .zip(bottom.rchunks_exact_mut(pitch))
    {
        a.swap_with_slice(b);
    }
}

fn check_renderer(renderer: Option<&CStr>) -> Result<(), String> {
    use retroflux_graphics::Acceleration;
    let Some(renderer) = renderer else {
        return Ok(());
    };
    let renderer = renderer.to_string_lossy();
    if Acceleration::from_renderer_name(&renderer) == Acceleration::Software {
        return Err(format!("software GL renderer: {renderer}"));
    }
    Ok(())
}

impl Gl {
    fn check_driver(self, reject_software: bool) -> Result<Self, String> {
        if !reject_software {
            return Ok(self);
        }
        let _current = self.bind().map_err(|e| e.to_string())?;
        let query = self
            .proc_address(c"glGetString")
            .ok_or("missing glGetString")?;
        // SAFETY: The platform loader supplied glGetString for this current
        // context. GL owns the resulting string until context destruction.
        let renderer = unsafe {
            let get: unsafe extern "system" fn(u32) -> *const std::ffi::c_char =
                std::mem::transmute(query);
            let name = get(glow::RENDERER);
            (!name.is_null()).then(|| CStr::from_ptr(name))
        };
        check_renderer(renderer)?;
        Ok(self)
    }

    #[cfg(target_os = "linux")]
    fn desktop_egl() -> Result<&'static egl::DynamicInstance, String> {
        EGL.as_ref()
            .map_err(Clone::clone)?
            .upcast::<egl::EGL1_5>()
            .ok_or_else(|| "desktop GL requires EGL 1.5".into())
    }

    #[cfg(target_os = "linux")]
    fn headless_display() -> Result<egl::Display, String> {
        let egl = Self::desktop_egl()?;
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
        Ok(display)
    }

    #[cfg(target_os = "linux")]
    fn create(request: retro_hw_render_callback) -> Result<Self, String> {
        let display = Self::headless_display()?;
        let egl = Self::desktop_egl()?;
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
        Self::desktop(request, egl, display, config)
    }

    #[cfg(target_os = "linux")]
    fn desktop(
        request: retro_hw_render_callback,
        egl: &'static egl::DynamicInstance,
        display: egl::Display,
        config: egl::Config,
    ) -> Result<Self, String> {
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
            egl: egl.downcast(),
            #[cfg(all(target_os = "linux", feature = "gles"))]
            gles: None,
            display,
            context: context.map_err(|e| e.to_string())?,
            request,
            target: None,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            transfer: None,
            #[cfg(feature = "gpu")]
            native: None,
        })
    }

    #[cfg(target_os = "linux")]
    fn embedded(&self) -> bool {
        #[cfg(feature = "gles")]
        return self.gles.is_some();
        #[cfg(not(feature = "gles"))]
        false
    }

    #[cfg(target_os = "linux")]
    fn pbuffer(&self) -> Option<egl::Surface> {
        #[cfg(all(target_os = "linux", feature = "gles"))]
        if let Some(surface) = &self.gles {
            return Some(surface.pbuffer);
        }
        None
    }

    fn read_target(&self) -> Result<&Target, &'static str> {
        let target = self.target.as_ref().ok_or("hardware frame before reset")?;
        if !self.is_current() {
            return Err("invalid GL context");
        }
        #[cfg(all(target_os = "linux", feature = "gles"))]
        if self.gles.as_ref().is_some_and(gles::Surface::shared) {
            return Err("GLES requires shared texture presentation");
        }
        Ok(target)
    }

    fn lost(&self) -> bool {
        self.target.as_ref().is_some_and(|target| target.lost.get())
    }

    pub(super) fn bind(&self) -> Result<Current, CoreError> {
        if self.lost() {
            return Err(CoreError::Hardware("GL context lost".into()));
        }
        self.make_current()
    }

    #[cfg(target_os = "linux")]
    fn make_current(&self) -> Result<Current, CoreError> {
        if self.egl.get_current_context().is_some() {
            return Err(CoreError::Hardware(
                "owner thread already has a current EGL context".into(),
            ));
        }
        let previous_api = self.egl.query_api();
        let surface = self.pbuffer();
        let api = if self.embedded() {
            egl::OPENGL_ES_API
        } else {
            egl::OPENGL_API
        };
        #[cfg(feature = "gpu")]
        let surface = surface.or_else(|| self.native.as_ref().map(|s| s.surface));
        self.egl
            .bind_api(api)
            .map_err(|e| CoreError::Hardware(e.to_string()))?;
        let current = Current {
            egl: self.egl,
            display: self.display,
            previous_api,
        };
        self.egl
            .make_current(self.display, surface, surface, Some(self.context))
            .map_err(|e| CoreError::Hardware(e.to_string()))?;
        Ok(current)
    }

    #[cfg(target_os = "linux")]
    fn is_current(&self) -> bool {
        self.egl.get_current_context() == Some(self.context)
    }

    pub(super) fn prepare(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<unsafe extern "C" fn(), CoreError> {
        if self.target.is_some() {
            return Err(CoreError::Hardware(
                "GL framebuffer already prepared".into(),
            ));
        }
        let _current = self.bind()?;
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if self.native.is_some() {
            // A hidden Wayland surface may never receive a frame callback.
            self.egl
                .swap_interval(self.display, 0)
                .map_err(|e| CoreError::Hardware(format!("cannot disable EGL vsync: {e}")))?;
        }
        self.target = Some(self.create_target(width, height)?);
        Ok(self.request.context_reset.expect("checked on negotiation"))
    }

    fn create_target(&self, width: u32, height: u32) -> Result<Box<Target>, CoreError> {
        // SAFETY: The session's GL or GLES context is current. The driver
        // dispatch table stays loaded for the lifetime of all GL calls.
        let gl = unsafe {
            glow::Context::from_loader_function_cstr(|name| {
                self.proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const _)
            })
        };
        let target = Target::new(gl, width, height, self.request.depth, self.request.stencil)
            .map_err(CoreError::Hardware)?;
        Ok(Box::new(target))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn proc_address(&self, symbol: &CStr) -> retro_proc_address_t {
        #[cfg(all(target_os = "linux", feature = "gles"))]
        if let Some(surface) = &self.gles
            && let Some(function) = surface.symbol(symbol)
        {
            return Some(function);
        }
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
        unsafe {
            let limit = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE) as u32;
            if width > limit || height > limit {
                return Err(format!(
                    "{width}x{height} exceeds GL renderbuffer limit {limit}"
                ));
            }
            let framebuffer = gl.create_framebuffer()?;
            let mut target = Self {
                lost: Cell::new(false),
                pack_row_bytes: gl.supported_extensions().contains("GL_APPLE_row_bytes"),
                pack_invert: gl.supported_extensions().contains("GL_MESA_pack_invert"),
                gl,
                framebuffer,
                width,
                height,
                attachments: Vec::new(),
            };
            if let Err(error) = target.attach(depth, stencil) {
                target.destroy();
                return Err(error);
            }
            Ok(target)
        }
    }

    unsafe fn attach(&mut self, depth: bool, stencil: bool) -> Result<(), String> {
        let gl = &self.gl;
        let es2 = gl.version().is_embedded && gl.version().major < 3;
        let extensions = gl.supported_extensions();
        if es2 && depth && stencil && !extensions.contains("GL_OES_packed_depth_stencil") {
            return Err("GLES 2 needs OES_packed_depth_stencil for this core".into());
        }
        // SAFETY: The new target's context is current, its dimensions checked.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
            let mut attach = |format, attachment| -> Result<(), String> {
                let buffer = gl.create_renderbuffer()?;
                self.attachments.push(buffer);
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(buffer));
                gl.renderbuffer_storage(
                    glow::RENDERBUFFER,
                    format,
                    self.width as i32,
                    self.height as i32,
                );
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    attachment,
                    glow::RENDERBUFFER,
                    Some(buffer),
                );
                Ok(())
            };
            let color = if es2 && !extensions.contains("GL_OES_rgb8_rgba8") {
                glow::RGBA4
            } else {
                glow::RGBA8
            };
            attach(color, glow::COLOR_ATTACHMENT0)?;
            if depth && stencil {
                // OES_packed_depth_stencil shares storage, not an attachment enum.
                attach(glow::DEPTH24_STENCIL8, glow::DEPTH_ATTACHMENT)?;
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    glow::STENCIL_ATTACHMENT,
                    glow::RENDERBUFFER,
                    self.attachments.last().copied(),
                );
            } else if depth {
                attach(
                    if es2 {
                        glow::DEPTH_COMPONENT16
                    } else {
                        glow::DEPTH_COMPONENT24
                    },
                    glow::DEPTH_ATTACHMENT,
                )?;
            }
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE
                || gl.get_error() != glow::NO_ERROR
            {
                return Err("incomplete GL framebuffer".into());
            }
            // Renderbuffer storage starts undefined. A core may draw just a
            // subrectangle or depth-test its first frame without clearing.
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            gl.viewport(0, 0, self.width as i32, self.height as i32);
        }
        Ok(())
    }

    unsafe fn destroy(self) {
        // SAFETY: The owner made this context current before teardown.
        unsafe {
            self.gl.delete_framebuffer(self.framebuffer);
            for buffer in self.attachments {
                self.gl.delete_renderbuffer(buffer);
            }
        }
    }

    fn destroy_callback(&self, callback: retro_hw_context_reset_t) -> retro_hw_context_reset_t {
        callback.filter(|_| !self.lost.get())
    }

    // Loss can be reported only once. Never retry a fallback transfer or
    // delete names on a context already known to be lost.
    fn error_code(&self) -> Result<u32, &'static str> {
        if self.lost.get() {
            return Err("GL context lost");
        }
        // SAFETY: Transfer callers have checked the current GL context.
        let error = unsafe { self.gl.get_error() };
        if error == glow::CONTEXT_LOST {
            self.lost.set(true);
            return Err("GL context lost");
        }
        Ok(error)
    }

    fn no_error(&self) -> Result<bool, &'static str> {
        Ok(self.error_code()? == glow::NO_ERROR)
    }

    fn clear_errors(&self) -> Result<(), &'static str> {
        // GL errors are sticky. Ignore stale errors from the core, but
        // bound the drain in case the context itself was lost.
        for _ in 0..8 {
            if self.no_error()? {
                return Ok(());
            }
        }
        Err("persistent GL error before frame transfer")
    }

    fn read(
        &self,
        width: u32,
        height: u32,
        pixels: &mut [u8],
        flip: bool,
    ) -> Result<(), &'static str> {
        self.clear_errors()?;
        let gl = &self.gl;
        // SAFETY: The context and dimensions were checked by read(). Unbind
        // any pixel pack buffer and override all relevant pack parameters so
        // the driver writes precisely width * height native XRGB words.
        unsafe {
            let fbo = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let pack = gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING);
            // APPLE byte stride overrides both alignment and row length.
            // MESA can reverse the rows directly during readback.
            let fields = [
                Some((glow::PACK_ALIGNMENT, 4)),
                Some((glow::PACK_ROW_LENGTH, 0)),
                Some((glow::PACK_SKIP_PIXELS, 0)),
                Some((glow::PACK_SKIP_ROWS, 0)),
                Some((glow::PACK_SWAP_BYTES, 0)),
                self.pack_row_bytes.then_some((PACK_ROW_BYTES_APPLE, 0)),
                self.pack_invert
                    .then_some((PACK_INVERT_MESA, i32::from(flip))),
            ];
            let saved =
                fields.map(|entry| entry.map(|(field, _)| (field, gl.get_parameter_i32(field))));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            for (field, value) in fields.into_iter().flatten() {
                gl.pixel_store_i32(field, value);
            }
            let read = gl.get_parameter_i32(glow::READ_BUFFER);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            // Never hand a host pointer to GL if tight packing failed.
            let ready = self.no_error()?;
            if ready {
                gl.read_pixels(
                    0,
                    0,
                    width as i32,
                    height as i32,
                    glow::BGRA,
                    glow::UNSIGNED_INT_8_8_8_8_REV,
                    glow::PixelPackData::Slice(Some(pixels)),
                );
            }
            gl.read_buffer(read as u32);
            for (field, value) in saved.into_iter().flatten() {
                gl.pixel_store_i32(field, value);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, pack);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, fbo);
            if !self.no_error()? || !ready {
                return Err("GL frame readback failed");
            }
        }
        Ok(())
    }
}
