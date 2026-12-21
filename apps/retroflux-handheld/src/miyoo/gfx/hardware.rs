//! The worker owns one SDK context from framebuffer setup through restoration.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

use super::{PIXELS, Panel, Result};

unsafe extern "C" {
    fn mini_panel_open() -> *mut c_void;
    fn mini_panel_close(handle: *mut c_void) -> c_int;
    fn mini_panel_blit(handle: *mut c_void, page: u32, pixels: *const u16) -> c_int;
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
        self.blit(1, &source)?;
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
    fn blit(&mut self, page: u32, pixels: &[u16]) -> Result<()> {
        assert_eq!(pixels.len(), PIXELS);
        // SAFETY: The shim copies one entire frame into its own DMA mapping
        // and waits for completion before the next blit or pan.
        if unsafe { mini_panel_blit(self.0.as_ptr(), page, pixels.as_ptr()) } != 0 {
            return Err("MI_GFX blit or fence failed".into());
        }
        Ok(())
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
