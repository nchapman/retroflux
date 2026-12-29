//! Lets either side of a shared frame go on before the GPU has finished it.
use std::ffi::c_void;
use std::sync::Arc;

use khronos_egl as egl;
use retroflux_video::GlesReady;

use super::{EGL, Egl};

type RawSync = *mut c_void;
type Create = unsafe extern "system" fn(*mut c_void, u32, *const egl::Int) -> RawSync;
type Destroy = unsafe extern "system" fn(*mut c_void, RawSync) -> u32;
type ClientWait = unsafe extern "system" fn(*mut c_void, RawSync, egl::Int, u64) -> egl::Int;

const SYNC_FENCE_KHR: u32 = 0x30f9;
const CONDITION_SATISFIED_KHR: egl::Int = 0x30f6;
// A frame this late means that the GPU is lost, not that it is slow.
const PATIENCE_NS: u64 = 2_000_000_000;

/// EGL_KHR_fence_sync, which works across contexts and from GLES 2.
#[derive(Clone, Copy)]
pub struct GlesFences {
    display: egl::Display,
    create: Create,
    destroy: Destroy,
    wait: ClientWait,
}

impl GlesFences {
    /// Fences for the window's own drawing, if its driver has them.
    ///
    /// # Safety
    /// Keep the current EGL display initialized until every fence is gone.
    pub unsafe fn current() -> Option<Self> {
        let egl = EGL.as_ref().ok()?;
        Self::new(egl, egl.get_current_display()?)
    }

    pub(super) fn new(egl: &Egl, display: egl::Display) -> Option<Self> {
        egl.query_string(Some(display), egl::EXTENSIONS)
            .ok()?
            .to_bytes()
            .split(|&b| b == b' ')
            .any(|name| name == b"EGL_KHR_fence_sync")
            .then_some(())?;
        let create = egl.get_proc_address("eglCreateSyncKHR")?;
        let destroy = egl.get_proc_address("eglDestroySyncKHR")?;
        let wait = egl.get_proc_address("eglClientWaitSyncKHR")?;
        // SAFETY: The display advertises the extension that defines these
        // three signatures. The driver stays loaded for the whole process.
        unsafe {
            Some(Self {
                display,
                create: std::mem::transmute::<extern "system" fn(), Create>(create),
                destroy: std::mem::transmute::<extern "system" fn(), Destroy>(destroy),
                wait: std::mem::transmute::<extern "system" fn(), ClientWait>(wait),
            })
        }
    }

    /// Mark the end of the commands issued so far on the current context.
    /// Flush after this, or a wait can last until its time limit.
    pub fn insert(self) -> Option<Arc<dyn GlesReady>> {
        // SAFETY: The caller's GLES context is current on this display. A null
        // attribute list selects the defaults.
        let sync =
            unsafe { (self.create)(self.display.as_ptr(), SYNC_FENCE_KHR, std::ptr::null()) };
        if sync.is_null() {
            return None;
        }
        Some(Arc::new(Fence {
            fences: self,
            sync: sync as usize,
        }))
    }
}

struct Fence {
    fences: GlesFences,
    // An address, so that the window thread can hold it too.
    sync: usize,
}

// SAFETY: EGL lets any thread wait for or destroy a sync object, with or
// without a context. The display outlives every frame (GlesOutput::current).
unsafe impl Send for Fence {}
// SAFETY: As above. Waiting doesn't change the object.
unsafe impl Sync for Fence {}

impl GlesReady for Fence {
    fn wait(&self) -> bool {
        // SAFETY: This object owns a live sync of this display.
        unsafe {
            (self.fences.wait)(
                self.fences.display.as_ptr(),
                self.sync as RawSync,
                0,
                PATIENCE_NS,
            ) == CONDITION_SATISFIED_KHR
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        // SAFETY: Destroy the sync that this object owns, exactly once.
        unsafe { (self.fences.destroy)(self.fences.display.as_ptr(), self.sync as RawSync) };
    }
}
