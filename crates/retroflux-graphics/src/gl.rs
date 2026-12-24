//! Desktop OpenGL Core on the host's current context. The host owns the
//! context and target. Only use raw GL calls during renderer hooks, on the
//! owner thread. Never retain or delete borrowed names, swap buffers, or
//! perform driver cleanup from `Drop` (the context may already be lost).

use std::{ffi::c_void, marker::PhantomData, num::NonZeroU32, rc::Rc};

pub use glow;
use glow::HasContext;
use retroflux_core::graphics::{Api, Backend, GlRequirements, GraphicsError};

/// Dispatch table for one live context generation, not a window or device owner.
pub struct GlContext {
    gl: glow::Context,
    framebuffer: Option<glow::NativeFramebuffer>,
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
    pub unsafe fn load(
        mut loader: impl FnMut(&str) -> *const c_void,
    ) -> Result<Self, GraphicsError> {
        // glow needs these queries during construction, before we can ask it
        // which version the driver provided. Missing entry points otherwise panic.
        for name in ["glGetString", "glGetIntegerv", "glGetStringi"] {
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
        Ok(Self {
            gl,
            framebuffer: None,
            _owner_thread: PhantomData,
        })
    }

    pub fn gl(&self) -> &glow::Context {
        &self.gl
    }

    /// Host: set the borrowed draw target for this frame, not the generation.
    /// Zero denotes the context's default framebuffer.
    pub fn set_framebuffer(&mut self, fbo: u32) {
        self.framebuffer = NonZeroU32::new(fbo).map(glow::NativeFramebuffer);
    }
}

impl Backend for GlContext {
    type Requirements = GlRequirements;
    type Frame<'a> = GlFrame<'a>;

    fn api(requirements: GlRequirements) -> Api {
        Api::Gl(requirements)
    }

    fn frame(&self, extent: (u32, u32), invalidated: bool) -> GlFrame<'_> {
        GlFrame {
            context: self,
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
    extent: (u32, u32),
    invalidated: bool,
}

impl GlFrame<'_> {
    pub fn gl(&self) -> &glow::Context {
        self.context.gl()
    }

    pub fn framebuffer(&self) -> Option<glow::NativeFramebuffer> {
        self.context.framebuffer
    }

    pub fn extent(&self) -> (u32, u32) {
        self.extent
    }

    /// Refresh derived guest data after a discontinuity such as restore.
    pub fn invalidated(&self) -> bool {
        self.invalidated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal GL query surface used by glow during construction. No native
    // context or window required; render tests belong to a real device host.
    extern "system" fn version(_: u32) -> *const u8 {
        c"3.3 Test".as_ptr().cast()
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
