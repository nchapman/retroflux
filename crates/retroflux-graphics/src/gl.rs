//! Desktop OpenGL Core on the host's current context. The host owns the
//! context and target. Only use raw GL calls during renderer hooks, on the
//! owner thread. Never retain or delete borrowed names, swap buffers, or
//! perform driver cleanup from `Drop` (the context may already be lost).

#[cfg(feature = "gl")]
use std::ffi::c_void;
use std::{cell::Cell, ffi::CStr, marker::PhantomData, num::NonZeroU32, rc::Rc};

pub use glow;
#[cfg(feature = "gl")]
use glow::HasContext;
#[cfg(feature = "gl")]
use retroflux_core::graphics::GraphicsError;
use retroflux_core::graphics::{Api, Backend, GlRequirements};

use crate::Acceleration;

/// Dispatch table for one live context generation, not a window or device owner.
pub struct GlContext {
    gl: glow::Context,
    acceleration: Acceleration,
    next_framebuffer: Cell<Option<u32>>,
    _owner_thread: PhantomData<Rc<()>>,
}

impl GlContext {
    /// Load a desktop core profile. The host must also check the version and
    /// target attachments against the selected renderer's requirements.
    ///
    /// # Safety
    /// The context must be current on this thread while loading and during
    /// every renderer hook. `loader` must return the correct GL function for
    /// each name or null for unavailable functions. Keep the implementation
    /// loaded until the last call; abandon this table on context loss.
    #[cfg(feature = "gl")]
    pub unsafe fn load(
        mut loader: impl FnMut(&str) -> *const c_void,
    ) -> Result<Self, GraphicsError> {
        // glow needs these queries during construction, before we can ask it
        // which version the driver provided. Missing entry points otherwise panic.
        let query = loader("glGetString");
        if query.is_null() {
            return Err("GL Core: missing glGetString".into());
        }
        for name in ["glGetIntegerv", "glGetStringi"] {
            if loader(name).is_null() {
                return Err(format!("GL Core: missing {name}").into());
            }
        }
        // SAFETY: The caller guarantees current context and valid dispatch.
        let gl = unsafe { glow::Context::from_loader_function(loader) };
        let version = gl.version();
        if version.is_embedded || (version.major, version.minor) < (3, 2) {
            return Err(format!("GL Core profile required, got {version:?}").into());
        }
        // SAFETY: CONTEXT_PROFILE_MASK is a scalar query on desktop GL >= 3.2.
        let profile = unsafe { gl.get_parameter_i32(glow::CONTEXT_PROFILE_MASK) };
        if profile as u32 & glow::CONTEXT_CORE_PROFILE_BIT == 0 {
            return Err(
                format!("GL Core profile required, got {version:?} profile {profile:#x}").into(),
            );
        }
        // SAFETY: The loader supplied glGetString for this current context.
        let get_string: unsafe extern "system" fn(u32) -> *const u8 =
            unsafe { std::mem::transmute(query) };
        // SAFETY: The same context is still current.
        Ok(unsafe { Self::from_dispatch(gl, get_string) })
    }

    /// # Safety
    /// Supply glGetString for the current GL or GLES context.
    pub(crate) unsafe fn from_dispatch(
        gl: glow::Context,
        get_string: unsafe extern "system" fn(u32) -> *const u8,
    ) -> Self {
        // Query only while current. Unlike glow's string helper, tolerate a
        // missing renderer string, including on minimal test dispatch tables.
        // SAFETY: RENDERER is supported by both GL and GLES.
        let raw = unsafe { get_string(glow::RENDERER) };
        let acceleration = if raw.is_null() {
            Acceleration::Unknown
        } else {
            // SAFETY: GL owns the non-null, nul-terminated renderer string.
            let name = unsafe { CStr::from_ptr(raw.cast()) };
            Acceleration::from_renderer_name(&name.to_string_lossy())
        };
        Self {
            acceleration,
            gl,
            next_framebuffer: Cell::new(None),
            _owner_thread: PhantomData,
        }
    }

    /// Classification captured while loading this context generation.
    pub fn acceleration(&self) -> Acceleration {
        self.acceleration
    }

    pub fn gl(&self) -> &glow::Context {
        &self.gl
    }

    /// Host: install a one-shot target immediately before calling `Driver::render`.
    /// Zero denotes the context's default framebuffer.
    pub fn set_framebuffer(&mut self, fbo: u32) {
        self.next_framebuffer.set(Some(fbo));
    }
}

impl Backend for GlContext {
    type Requirements = GlRequirements;
    type Frame<'a> = GlFrame<'a>;

    fn api(requirements: GlRequirements) -> Api {
        Api::Gl(requirements)
    }

    fn frame(&self, extent: (u32, u32), invalidated: bool) -> GlFrame<'_> {
        // Intermediate work can borrow this context, but not a past target.
        let fbo = self
            .next_framebuffer
            .take()
            .expect("no active GL draw target");
        GlFrame {
            context: self,
            framebuffer: NonZeroU32::new(fbo).map(glow::NativeFramebuffer),
            extent,
            invalidated,
        }
    }
}

/// Borrowed draw target. Bind `framebuffer()` and draw the entire active
/// `extent()`; its previous contents are unspecified, even on a cache hit.
///
/// ```compile_fail
/// use retroflux_graphics::gl::GlFrame;
/// fn keep(frame: GlFrame<'_>) -> GlFrame<'static> { frame }
/// ```
/// ```compile_fail
/// use retroflux_graphics::gl::GlFrame;
/// fn send(frame: GlFrame<'_>) {
///     std::thread::scope(|s| { s.spawn(move || frame.extent()); });
/// }
/// ```
pub struct GlFrame<'a> {
    context: &'a GlContext,
    framebuffer: Option<glow::NativeFramebuffer>,
    extent: (u32, u32),
    invalidated: bool,
}

impl GlFrame<'_> {
    pub fn gl(&self) -> &glow::Context {
        self.context.gl()
    }

    pub fn framebuffer(&self) -> Option<glow::NativeFramebuffer> {
        self.framebuffer
    }

    pub fn extent(&self) -> (u32, u32) {
        self.extent
    }

    /// Refresh derived guest data after a discontinuity such as restore.
    pub fn invalidated(&self) -> bool {
        self.invalidated
    }
}

#[cfg(all(test, feature = "gl"))]
mod tests {
    use super::*;

    // Minimal GL query surface used by glow during construction. No native
    // context or window required; render tests belong to a real device host.
    extern "system" fn version(name: u32) -> *const u8 {
        match name {
            glow::RENDERER => c"llvmpipe".as_ptr().cast(),
            _ => c"3.3 Test".as_ptr().cast(),
        }
    }

    extern "system" fn extension(_: u32, _: u32) -> *const u8 {
        std::ptr::null()
    }

    unsafe extern "system" fn integer(name: u32, out: *mut i32) {
        // SAFETY: GL scalar queries supply one writable GLint.
        unsafe { out.write(i32::from(name == glow::CONTEXT_PROFILE_MASK)) };
    }

    fn loader(name: &str) -> *const c_void {
        match name {
            "glGetString" => version as *const c_void,
            "glGetStringi" => extension as *const c_void,
            "glGetIntegerv" => integer as *const c_void,
            _ => std::ptr::null(),
        }
    }

    #[test]
    fn frame_borrows_the_current_target_not_the_initial_one() {
        // SAFETY: The mock provides the typed GL queries used by load.
        let mut context = unsafe { GlContext::load(loader) }.unwrap();
        assert_eq!(context.acceleration(), Acceleration::Software);
        context.set_framebuffer(42);
        let first = context.frame((16, 8), true);
        assert_eq!(first.framebuffer().unwrap().0.get(), 42);
        assert_eq!(first.extent(), (16, 8));
        assert!(first.invalidated());
        context.set_framebuffer(0);
        let next = context.frame((8, 4), false);
        assert_eq!(next.framebuffer(), None);
        assert_eq!(next.extent(), (8, 4));
        assert!(!next.invalidated());
    }

    #[test]
    #[should_panic(expected = "no active GL draw target")]
    fn intermediate_work_cannot_recover_the_previous_draw_target() {
        // SAFETY: The mock provides the typed GL queries used by load.
        let mut context = unsafe { GlContext::load(loader) }.unwrap();
        context.set_framebuffer(42);
        assert_eq!(
            context.frame((16, 8), true).framebuffer().unwrap().0.get(),
            42
        );
        let _stale = context.frame((16, 8), false);
    }

    #[test]
    fn gles_is_not_desktop_core() {
        extern "system" fn es_version(_: u32) -> *const u8 {
            c"OpenGL ES 3.2 Test".as_ptr().cast()
        }
        // SAFETY: Same query ABI as the desktop mock, but advertising GLES.
        let result = unsafe {
            GlContext::load(|name| {
                if name == "glGetString" {
                    es_version as *const c_void
                } else {
                    loader(name)
                }
            })
        };
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("GL Core profile required")
        );
    }

    #[test]
    fn missing_query_is_a_load_error() {
        // SAFETY: As above, with one unavailable entry point reported as null.
        let result = unsafe {
            GlContext::load(|name| {
                if name == "glGetStringi" {
                    std::ptr::null()
                } else {
                    loader(name)
                }
            })
        };
        assert!(result.err().unwrap().to_string().contains("glGetStringi"));
    }
}
