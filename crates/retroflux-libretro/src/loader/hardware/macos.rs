//! One offscreen CGL context per session. No AppKit view or window is needed,
//! so the same path works in Lab workers and in the desktop player.

use std::ffi::{CStr, c_void};
use std::ptr::{NonNull, null_mut};

use libloading::Library;
use retroflux_libretro_sys::{retro_hw_render_callback, retro_proc_address_t};

use super::{CoreError, Gl};

// OpenGL.framework: CGLTypes.h, OpenGL.h and CGLCurrent.h. The framebuffer
// attachments belong to the shared GL path, not the native pixel format.
const OPENGL_PROFILE: u32 = 99;
const GL4_CORE: u32 = 0x4100;
const ALLOW_OFFLINE_RENDERERS: u32 = 96;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(attrs: *const u32, format: *mut *mut c_void, count: *mut i32) -> i32;
    fn CGLReleasePixelFormat(format: *mut c_void);
    fn CGLCreateContext(format: *mut c_void, share: *mut c_void, context: *mut *mut c_void) -> i32;
    fn CGLRetainContext(context: *mut c_void) -> *mut c_void;
    fn CGLReleaseContext(context: *mut c_void);
    fn CGLGetCurrentContext() -> *mut c_void;
    fn CGLSetCurrentContext(context: *mut c_void) -> i32;
}

pub(super) struct Context {
    handle: NonNull<c_void>,
    framework: Library,
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: This is our single owned reference from CGLCreateContext.
        unsafe { CGLReleaseContext(self.handle.as_ptr()) };
    }
}

pub(in crate::loader) struct Current(*mut c_void);

impl Drop for Current {
    fn drop(&mut self) {
        // SAFETY: The guard stays on the owner thread and holds a reference
        // to any prior context until its binding has been restored.
        unsafe {
            let status = CGLSetCurrentContext(self.0);
            if status != 0 {
                retroflux_core::log!("Could not restore previous CGL context ({status})");
            }
            if !self.0.is_null() {
                CGLReleaseContext(self.0);
            }
        }
    }
}

impl Gl {
    pub(super) fn create(request: retro_hw_render_callback) -> Result<Self, String> {
        // Even the 3.3 test core needs the 4.1 profile on macOS. Never accept
        // a higher request and let the core call unavailable GL entry points.
        if (request.version_major, request.version_minor) > (4, 1) {
            return Err("macOS supports at most OpenGL Core 4.1".into());
        }
        // SAFETY: Resolve only against the same system framework linked above.
        let framework =
            unsafe { Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL") }
                .map_err(|e| e.to_string())?;
        let attrs = [OPENGL_PROFILE, GL4_CORE, ALLOW_OFFLINE_RENDERERS, 0];
        let mut format = null_mut();
        let mut count = 0;
        let mut handle = null_mut();
        // SAFETY: The attribute list is terminated and both calls have valid
        // output slots. Release the chosen format even if context creation fails.
        unsafe {
            let status = CGLChoosePixelFormat(attrs.as_ptr(), &mut format, &mut count);
            if status != 0 || format.is_null() {
                return Err(format!("CGLChoosePixelFormat failed ({status})"));
            }
            let status = CGLCreateContext(format, null_mut(), &mut handle);
            CGLReleasePixelFormat(format);
            if status != 0 {
                return Err(format!("CGLCreateContext failed ({status})"));
            }
        }
        let handle = NonNull::new(handle).ok_or("CGL returned a null context")?;
        Ok(Self {
            context: Context { handle, framework },
            request,
            target: None,
            #[cfg(feature = "gpu")]
            transfer: None,
        })
    }

    pub(super) fn make_current(&self) -> Result<Current, CoreError> {
        // SAFETY: The session is thread-bound. Keep the previous context alive
        // across the switch, including when the host also uses OpenGL.
        unsafe {
            let previous = Current(CGLGetCurrentContext());
            if !previous.0.is_null() {
                CGLRetainContext(previous.0);
            }
            let status = CGLSetCurrentContext(self.context.handle.as_ptr());
            if status != 0 {
                return Err(CoreError::Hardware(format!(
                    "CGLSetCurrentContext failed ({status})"
                )));
            }
            Ok(previous)
        }
    }

    pub(super) fn is_current(&self) -> bool {
        // SAFETY: Only read this thread's current binding.
        unsafe { CGLGetCurrentContext() == self.context.handle.as_ptr() }
    }

    pub(super) fn proc_address(&self, symbol: &CStr) -> retro_proc_address_t {
        // SAFETY: The symbol is a GL entry point, returned as an opaque address
        // for the caller to cast to its actual signature. The framework is linked.
        unsafe {
            self.context
                .framework
                .get::<unsafe extern "C" fn()>(symbol.to_bytes_with_nul())
        }
        .ok()
        .map(|f| *f)
    }
}

#[cfg(feature = "gpu")]
impl super::Hardware {
    pub(in crate::loader) fn connect(
        &mut self,
        output: retroflux_gpu::Output,
    ) -> Result<(), String> {
        match self {
            Self::Vulkan { backend, .. } => backend.connect(output),
            Self::Gl(gl) if gl.transfer.is_none() => {
                gl.transfer = Some(super::metal::Transfer::new(output));
                Ok(())
            }
            Self::Gl(_) => Err("display already connected".into()),
        }
    }

    pub(in crate::loader) fn render(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Option<retroflux_gpu::Frame>, String> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame size".into());
        }
        match self {
            Self::Vulkan {
                backend, request, ..
            } => backend.render(width, height, request.bottom_left_origin),
            Self::Gl(gl) => {
                let Some(mut transfer) = gl.transfer.take() else {
                    return Ok(None);
                };
                // A transient binding error must leave the mailbox intact for
                // the next call under the owning context. Transfer handles
                // cleanup of failed blits while that context is current.
                let result = gl.read_target().map_err(String::from).and_then(|target| {
                    transfer.render(target, width, height, gl.request.bottom_left_origin)
                });
                gl.transfer = Some(transfer);
                result.map(Some)
            }
        }
    }
}

#[test]
fn core_calls_restore_the_hosts_gl_binding() {
    // SAFETY: The descriptor contains only integers, bools and optional callbacks.
    let request = unsafe { std::mem::zeroed::<retro_hw_render_callback>() };
    let host = Gl::create(request).unwrap();
    let core = Gl::create(request).unwrap();
    let _host = host.bind().unwrap();
    {
        let _call = core.bind().unwrap();
        assert!(core.is_current());
    }
    assert!(host.is_current());
}
