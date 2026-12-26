//! OpenGL ES on the host's owner thread. The host manages context and target
//! lifetimes. Don't cache framebuffers, swap buffers or call GL from `Drop`.
use std::ffi::{CStr, c_void};

pub use glow;
use glow::HasContext;
use retroflux_core::graphics::{Api, Backend, GlesRequirements, GraphicsError};

use crate::Acceleration;
use crate::gl::GlContext;
pub use crate::gl::GlFrame as GlesFrame;

/// Dispatch for a single GLES context generation. Shares the GL target
/// protocol, but never accepts desktop GL or assumes a core profile.
pub struct GlesContext(GlContext);

impl GlesContext {
    /// Load the actual context, not just the version accepted at negotiation.
    /// The host separately verifies attachments when acquiring the draw target.
    ///
    /// # Safety
    /// Keep this context current on the owner thread during loading and all
    /// hooks. Return the correct, stable function for each name or null for
    /// unavailable symbols. Retain the library and abandon dispatch on loss.
    pub unsafe fn load(
        mut loader: impl FnMut(&str) -> *const c_void,
        requirements: GlesRequirements,
    ) -> Result<Self, GraphicsError> {
        // glow chooses how to enumerate extensions from the *actual* version.
        // ES 2 has no glGetStringi; ES 3 may need it even for an ES 2 renderer.
        let query = loader("glGetString");
        if query.is_null() || loader("glGetIntegerv").is_null() {
            return Err("GLES: missing glGetString or glGetIntegerv".into());
        }
        // SAFETY: The loader contract supplies glGetString for the current context.
        let get_string: unsafe extern "system" fn(u32) -> *const u8 =
            unsafe { std::mem::transmute(query) };
        // SAFETY: VERSION is a valid string query on all supported contexts.
        let raw = unsafe { get_string(glow::VERSION) };
        if raw.is_null() {
            return Err("GLES: no current version".into());
        }
        // SAFETY: GL owns this non-null, nul-terminated version string.
        let version = unsafe { CStr::from_ptr(raw.cast()) }.to_str()?;
        let Some(number) = version.strip_prefix("OpenGL ES ") else {
            return Err(format!("GLES required, got {version}").into());
        };
        if !number.starts_with("2.") && loader("glGetStringi").is_null() {
            return Err("GLES: missing glGetStringi".into());
        }
        // SAFETY: The caller guarantees valid dispatch for this generation.
        let gl = unsafe { glow::Context::from_loader_function(loader) };
        let actual = gl.version();
        let (major, minor) = requirements.version.numbers();
        if !actual.is_embedded || (actual.major, actual.minor) < (major.into(), minor.into()) {
            return Err(format!("GLES {major}.{minor} required, got {version}").into());
        }
        // SAFETY: Same current context and glGetString as the version query.
        Ok(Self(unsafe { GlContext::from_dispatch(gl, get_string) }))
    }

    /// Classification captured while loading this context generation.
    pub fn acceleration(&self) -> Acceleration {
        self.0.acceleration()
    }

    pub fn gl(&self) -> &glow::Context {
        self.0.gl()
    }

    /// Supply the next draw target. Zero selects the default framebuffer.
    pub fn set_framebuffer(&mut self, fbo: u32) {
        self.0.set_framebuffer(fbo);
    }
}

impl Backend for GlesContext {
    type Requirements = GlesRequirements;
    type Frame<'a> = GlesFrame<'a>;

    fn api(mut requirements: GlesRequirements) -> Api {
        requirements.depth |= requirements.stencil;
        Api::Gles(requirements)
    }

    fn frame(&self, extent: (u32, u32), invalidated: bool) -> GlesFrame<'_> {
        self.0.frame(extent, invalidated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::graphics::GlesVersion;

    extern "system" fn es2(name: u32) -> *const u8 {
        match name {
            glow::VERSION => c"OpenGL ES 2.0 Test".as_ptr().cast(),
            glow::EXTENSIONS => c"GL_OES_rgb8_rgba8".as_ptr().cast(),
            _ => std::ptr::null(),
        }
    }
    extern "system" fn integer(_: u32, _: *mut i32) {}

    fn load(version: GlesVersion) -> Result<GlesContext, GraphicsError> {
        let loader = |name: &str| match name {
            "glGetString" => es2 as *const c_void,
            "glGetIntegerv" => integer as *const c_void,
            _ => std::ptr::null(),
        };
        // SAFETY: The mock implements the ES 2 construction queries only.
        unsafe { GlesContext::load(loader, GlesRequirements::new(version)) }
    }

    #[test]
    fn es2_without_indexed_extensions_can_render_to_zero_or_named_targets() {
        let mut context = load(GlesVersion::Es20).unwrap();
        assert_eq!(context.acceleration(), Acceleration::Unknown);
        assert!(
            context
                .gl()
                .supported_extensions()
                .contains("GL_OES_rgb8_rgba8")
        );
        context.set_framebuffer(0);
        assert!(context.frame((2, 1), true).framebuffer().is_none());
        context.set_framebuffer(5);
        assert_eq!(
            context.frame((2, 1), false).framebuffer().unwrap().0.get(),
            5
        );
        assert!(load(GlesVersion::Es30).is_err());
    }
}
