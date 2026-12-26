//! SDL 1.2 owns one global video mode. Never retain pixels across a flip.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use retroflux_frontend::AppResult;

use super::Device;

unsafe extern "C" {
    fn mini_open(width: c_int, height: c_int, use_32bit: c_int, lessui: c_int) -> *mut c_void;
    fn mini_lock(
        screen: *mut c_void,
        width: c_int,
        height: c_int,
        bytes: c_int,
        stride: *mut c_int,
    ) -> *mut c_void;
    fn mini_unlock(screen: *mut c_void);
    fn mini_poll(key: *mut c_int) -> c_int;
    fn mini_tap(key: c_int) -> c_int;
    fn SDL_GetError() -> *mut c_char;
    fn mini_flip(screen: *mut c_void) -> c_int;
    fn mini_quit();
}

pub(super) fn error() -> String {
    // SAFETY: SDL owns the nul-terminated message. Copy before the next SDL call.
    unsafe { CStr::from_ptr(SDL_GetError()) }
        .to_string_lossy()
        .into_owned()
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub enum Event {
    Quit,
    Expose,
    Focus(bool),
    Key(i32, bool),
}

struct Surface {
    screen: NonNull<c_void>,
    size: (u32, u32),
}

impl Surface {
    fn with_pixels<T: bytemuck::Pod>(
        &mut self,
        draw: impl FnOnce(&mut [T], usize) -> AppResult<()>,
    ) -> AppResult<()> {
        struct Lock(NonNull<c_void>);
        impl Drop for Lock {
            fn drop(&mut self) {
                // SAFETY: Created exactly once per successful mini_lock.
                unsafe { mini_unlock(self.0.as_ptr()) };
            }
        }
        let (w, h) = self.size;
        let mut stride = 0;
        let bytes = size_of::<T>();
        assert!(matches!(bytes, 2 | 4));
        // SAFETY: Exclusive access to the live display; the shim checks the
        // dimensions, pixel format, pitch and alignment for this pixel size.
        let pixels = unsafe {
            mini_lock(
                self.screen.as_ptr(),
                w as i32,
                h as i32,
                bytes as i32,
                &mut stride,
            )
        };
        if pixels.is_null() {
            return Err(error().into());
        }
        let _lock = Lock(self.screen);
        let stride = stride as usize;
        let len = (h as usize - 1) * stride + w as usize;
        // SAFETY: SDL owns h rows with a u16 byte pitch and h <= 560.
        // All bit patterns are valid and the borrow cannot outlive the lock.
        draw(
            unsafe { std::slice::from_raw_parts_mut(pixels.cast(), len) },
            stride,
        )
    }
}

pub struct Video {
    display: Surface,
    native: Option<super::gfx::Presenter>,
    // Only the SDL fallback on Onion needs a separate logical RGB565 frame.
    logical: Option<Vec<u16>>,
    timing: Option<super::bench::Timing>,
}

impl Video {
    pub fn open(device: Device, native: bool) -> AppResult<Self> {
        if ACTIVE.swap(true, Ordering::Acquire) {
            return Err("SDL video is already open".into());
        }
        let size = device.size();
        // SAFETY: Exclusive video initialization, with a known panel mode.
        let screen = unsafe {
            mini_open(
                size.0 as i32,
                size.1 as i32,
                device.onion.into(),
                device.lessui.into(),
            )
        };
        let Some(screen) = NonNull::new(screen) else {
            let message = error();
            // SAFETY: No other SDL owner can be active, even on partial init.
            unsafe { mini_quit() };
            ACTIVE.store(false, Ordering::Release);
            return Err(message.into());
        };
        let mut video = Self {
            native: None,
            display: Surface { screen, size },
            logical: (device.onion && !native).then(|| vec![0; size.0 as usize * size.1 as usize]),
            timing: None,
        };
        if native {
            video.native = Some(super::gfx::Presenter::open()?);
        }
        Ok(video)
    }

    pub fn profile(&mut self) {
        self.timing = Some(super::bench::Timing::new());
    }

    pub fn finish(&mut self, report: bool) -> AppResult<()> {
        if let Some(mut native) = self.native.take() {
            native.finish(report)?;
        } else if report && let Some(timing) = self.timing.take() {
            timing.report();
        }
        Ok(())
    }

    // Dummy SDL only: a retained redraw must repaint the display without
    // touching the compositing buffer. Clear both to catch a skipped draw too.
    pub fn clear_smoke_buffers(&mut self) -> AppResult<()> {
        self.logical.as_mut().ok_or("Missing Onion buffer")?.fill(0);
        self.display.with_pixels(|pixels: &mut [u32], _| {
            pixels.fill(0);
            Ok(())
        })
    }

    pub fn check_streamed_scanout(&mut self) -> AppResult<()> {
        if self
            .logical
            .as_ref()
            .ok_or("Missing Onion buffer")?
            .iter()
            .any(|&p| p != 0)
        {
            return Err("Streamed frame wrote to the logical buffer".into());
        }
        self.check_scanout()
    }

    pub fn check_scanout(&mut self) -> AppResult<()> {
        let (w, h) = self.display.size;
        self.display.with_pixels(|pixels: &mut [u32], stride| {
            let left = w as usize / 4;
            let right = 3 * left;
            let bottom = (h as usize - 1) * stride;
            let corners =
                [left, right, bottom + left, bottom + right].map(|i| pixels[i] & 0xffffff);
            if corners != [0xffffff, 0x0000ff, 0x00ff00, 0xff0000] {
                return Err("Unexpected colors or rotation on 32-bit display".into());
            }
            Ok(())
        })
    }

    pub fn poll(&mut self) -> Option<Event> {
        let mut key = 0;
        // SAFETY: The event pump runs on the video thread and writes one int.
        match unsafe { mini_poll(&mut key) } {
            0 => None,
            1 => Some(Event::Quit),
            2 => Some(Event::Expose),
            n @ (3 | 4) => Some(Event::Focus(n == 3)),
            n @ (5 | 6) => Some(Event::Key(key, n == 5)),
            _ => unreachable!(),
        }
    }

    pub fn tap(&mut self, key: i32) -> AppResult<()> {
        // SAFETY: The event subsystem is live and copies both stack events.
        if unsafe { mini_tap(key) } < 0 {
            return Err(error().into());
        }
        Ok(())
    }

    /// Only Onion's SDL fallback has an upside-down XRGB8888 target.
    pub fn can_stream(&self, size: (u32, u32)) -> bool {
        self.logical.is_some() && self.display.size == size
    }

    pub fn present_stream(
        &mut self,
        draw: impl FnOnce(&mut [u32], usize) -> AppResult<()>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        let start = self.timing.as_ref().map(|_| Instant::now());
        self.display.with_pixels(draw)?;
        // Conversion is part of draw when scanlines go directly to SDL.
        self.flip(start, start.map(|_| Instant::now()), before)
    }

    pub fn present(
        &mut self,
        frame: Option<retroflux_video::FrameTiming>,
        draw: impl FnOnce(&mut [u16], usize) -> AppResult<()>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        let start = self.timing.as_ref().map(|_| Instant::now());
        let width = self.display.size.0 as usize;
        if let Some(native) = &mut self.native {
            draw(native.pixels()?, width)?;
            let drawn = start.map(|_| Instant::now());
            before();
            let times =
                start
                    .zip(drawn)
                    .zip(frame)
                    .map(|((start, drawn), frame)| super::gfx::Submission {
                        frame,
                        start,
                        drawn,
                        queued: Instant::now(),
                    });
            return native.submit(times);
        }
        let drawn = if let Some(logical) = &mut self.logical {
            draw(logical, width)?;
            let drawn = start.map(|_| Instant::now());
            self.display.with_pixels(|display, pitch| {
                super::scanout::present(logical, width, display, pitch, width);
                Ok(())
            })?;
            drawn
        } else {
            self.display.with_pixels(draw)?;
            start.map(|_| Instant::now())
        };
        self.flip(start, drawn, before)
    }

    fn flip(
        &mut self,
        start: Option<Instant>,
        drawn: Option<Instant>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        before();
        let converted = start.map(|_| Instant::now());
        // SAFETY: The surface is unlocked and remains owned by SDL.
        if unsafe { mini_flip(self.display.screen.as_ptr()) } < 0 {
            return Err(error().into());
        }
        if let (Some(timing), Some(start), Some(drawn), Some(converted)) =
            (&mut self.timing, start, drawn, converted)
        {
            timing.record(start, drawn, converted, Instant::now());
        }
        Ok(())
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // Stop direct framebuffer access before SDL restores the video mode.
        drop(self.native.take());
        // SAFETY: Video is the unique SDL owner. The host joins playback first.
        unsafe { mini_quit() };
        ACTIVE.store(false, Ordering::Release);
    }
}
