//! Only the renderer accesses MI_GFX. The pan worker owns a separate fbdev fd.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::os::fd::AsRawFd;
use std::ptr::NonNull;
use std::time::Instant;

use super::{Blit, PIXELS, Panel, Result};

unsafe extern "C" {
    fn mini_panel_open() -> *mut c_void;
    fn mini_panel_close(handle: *mut c_void) -> c_int;
    fn mini_panel_pixels(handle: *mut c_void) -> *mut u16;
    fn mini_panel_flush(handle: *mut c_void) -> c_int;
    fn mini_panel_blit(handle: *mut c_void, page: u32, fence: *mut u16) -> c_int;
    fn mini_panel_wait(handle: *mut c_void, fence: u16) -> c_int;
    fn mini_panel_readback(handle: *mut c_void, pixels: *mut u32) -> c_int;
    fn mini_panel_pan(fd: c_int, page: u32) -> c_int;
}

pub(super) fn pan_worker() -> std::io::Result<impl FnMut(u32) -> Result<()>> {
    let fb = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/fb0")?;
    Ok(move |page| {
        // SAFETY: The closure owns the fd and the shim checks the page index.
        if unsafe { mini_panel_pan(fb.as_raw_fd(), page) } != 0 {
            return Err("Framebuffer pan failed".into());
        }
        Ok(())
    })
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
        self.pixels().copy_from_slice(&source);
        self.blit(1, false)?;
        let mut actual = vec![0; PIXELS];
        // SAFETY: The completed hidden page contains exactly PIXELS u32s.
        if unsafe { mini_panel_readback(self.0.as_ptr(), actual.as_mut_ptr()) } != 0 {
            return Err("Cannot read MI_GFX test page".into());
        }
        let mut expected = vec![0; PIXELS];
        retroflux_video::RotatedXrgb8888::default()
            .target((640, 480), &mut expected, 640)?
            .blit(&source, 640)?;
        for (i, (a, b)) in actual.into_iter().zip(expected).enumerate() {
            if (a ^ b) & 0xffffff != 0 {
                return Err(format!("MI_GFX pixel {i}: {a:08x}, expected {b:08x}"));
            }
        }
        Ok(())
    }
}

impl Panel for Device {
    fn pixels(&mut self) -> &mut [u16] {
        // SAFETY: Open validated and initialized the aligned PIXELS mapping.
        // No buffer escapes this exclusive borrow. Blits fence before reuse.
        unsafe { std::slice::from_raw_parts_mut(mini_panel_pixels(self.0.as_ptr()), PIXELS) }
    }

    fn blit(&mut self, page: u32, profile: bool) -> Result<Option<Blit>> {
        let handle = self.0.as_ptr();
        let mut fence = 0;
        let stamp = || profile.then(Instant::now);
        // SAFETY: Exclusive mapping; no Rust pixel borrow during DMA.
        // A failed submission or wait aborts playback before the next draw.
        unsafe {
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
            Ok(flushed.map(|flushed| Blit {
                flushed,
                submitted: submitted.unwrap(),
                ready: Instant::now(),
            }))
        }
    }

    fn close(self: Box<Self>) -> Result<()> {
        let device = *self;
        let ptr = device.0;
        std::mem::forget(device);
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
