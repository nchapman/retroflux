//! The worker owns one SDK context from framebuffer setup through restoration.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

use super::{Blit, PIXELS, Panel, Result};
use std::time::Instant;

unsafe extern "C" {
    fn mini_panel_open() -> *mut c_void;
    fn mini_panel_close(handle: *mut c_void) -> c_int;
    fn mini_panel_copy(handle: *mut c_void, pixels: *const u16);
    fn mini_panel_flush(handle: *mut c_void) -> c_int;
    fn mini_panel_blit(handle: *mut c_void, page: u32, fence: *mut u16) -> c_int;
    fn mini_panel_wait(handle: *mut c_void, fence: u16) -> c_int;
    fn mini_panel_readback(handle: *mut c_void, pixels: *mut u32) -> c_int;
    fn mini_panel_pan(handle: *mut c_void, page: u32) -> c_int;
}

pub(super) struct Device(NonNull<c_void>);

impl Device {
    pub fn open() -> Result<Self> {
        // SAFETY: SDL has set the mode; no other presenter is running.
        let ptr = unsafe { mini_panel_open() };
        let mut device = Self(NonNull::new(ptr).ok_or("Cannot initialize MI_GFX")?);
        device.verify()?;
        Ok(device)
    }

    fn verify(&mut self) -> Result<()> {
        // Exercise all 65536 colors, row boundaries and rotation before the
        // first pan. Fail closed if the hardware expands colors differently.
        let source: Vec<_> = (0..PIXELS).map(|i| i as u16).collect();
        self.blit(1, &source, false)?;
        let mut actual = vec![0; PIXELS];
        // SAFETY: The completed hidden page contains exactly PIXELS u32s.
        if unsafe { mini_panel_readback(self.0.as_ptr(), actual.as_mut_ptr()) } != 0 {
            return Err("Cannot read MI_GFX test page".into());
        }
        let mut expected = vec![0; PIXELS];
        super::super::scanout::present(&source, 640, &mut expected, 640, 640);
        for (i, (a, b)) in actual.into_iter().zip(expected).enumerate() {
            if (a ^ b) & 0xffffff != 0 {
                return Err(format!("MI_GFX pixel {i}: {a:08x}, expected {b:08x}"));
            }
        }
        Ok(())
    }
}

impl Panel for Device {
    fn blit(&mut self, page: u32, pixels: &[u16], profile: bool) -> Result<Option<Blit>> {
        assert_eq!(pixels.len(), PIXELS);
        let handle = self.0.as_ptr();
        let mut fence = 0;
        let stamp = || profile.then(Instant::now);
        let acquired = stamp();
        // SAFETY: The worker exclusively owns the live mapping and copies one
        // full frame. The fence returned by this blit is waited before reuse.
        unsafe {
            mini_panel_copy(handle, pixels.as_ptr());
            let copied = stamp();
            if mini_panel_flush(handle) != 0 {
                return Err("DMA flush failed".into());
            }
            let flushed = stamp();
            if mini_panel_blit(handle, page, &mut fence) != 0 {
                return Err("MI_GFX blit failed".into());
            }
            let submitted = stamp();
            if mini_panel_wait(handle, fence) != 0 {
                return Err("MI_GFX fence failed".into());
            }
            Ok(acquired.map(|acquired| Blit {
                acquired,
                copied: copied.unwrap(),
                flushed: flushed.unwrap(),
                submitted: submitted.unwrap(),
                ready: Instant::now(),
            }))
        }
    }

    fn pan(&mut self, page: u32) -> Result<()> {
        // SAFETY: Exclusive context; the shim bounds-checks the page.
        if unsafe { mini_panel_pan(self.0.as_ptr(), page) } != 0 {
            return Err("Framebuffer pan failed".into());
        }
        Ok(())
    }

    fn close(self) -> Result<()> {
        let ptr = self.0;
        std::mem::forget(self);
        // SAFETY: Consumes the unique handle instead of Drop.
        if unsafe { mini_panel_close(ptr.as_ptr()) } != 0 {
            return Err("MI_GFX cleanup or framebuffer restoration failed".into());
        }
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: Roll back if verification fails or the worker unwinds.
        if unsafe { mini_panel_close(self.0.as_ptr()) } != 0 {
            eprintln!("MI_GFX rollback failed");
        }
    }
}
