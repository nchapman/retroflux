//! SDL 1.2 owns one global video mode. Never retain pixels across a flip.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use retroflux_frontend::{
    AppResult,
    ui::software::{SoftwareFrame, SoftwareOutput},
};
use retroflux_video::RotatedXrgb8888;

use super::Display;

unsafe extern "C" {
    fn mini_open(
        width: c_int,
        height: c_int,
        use_32bit: c_int,
        require_drain: c_int,
    ) -> *mut c_void;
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

enum Output {
    Direct,
    Converted {
        logical: Vec<u16>,
        scanout: RotatedXrgb8888,
    },
    Accelerated(super::gfx::Presenter),
}

pub struct Video {
    // Rust drops fields in declaration order. Stop the pan worker and
    // restore fbdev before Surface drops the shared SDL mode.
    output: Output,
    display: Surface,
    timing: Option<super::bench::Timing>,
}

impl Video {
    pub fn open(mode: Display) -> AppResult<Self> {
        if ACTIVE.swap(true, Ordering::Acquire) {
            return Err("SDL video is already open".into());
        }
        let size = mode.size();
        let (use_32bit, require_drain) = match mode {
            Display::DirectRgb565 { require_drain, .. } => (false, require_drain),
            Display::RotatedXrgb8888 | Display::MiGfx => (true, false),
        };
        // SAFETY: Exclusive video initialization, with a known panel mode.
        let screen = unsafe {
            mini_open(
                size.0 as i32,
                size.1 as i32,
                use_32bit.into(),
                require_drain.into(),
            )
        };
        let Some(screen) = NonNull::new(screen) else {
            let message = error();
            // SAFETY: No other SDL owner can be active, even on partial init.
            unsafe { mini_quit() };
            ACTIVE.store(false, Ordering::Release);
            return Err(message.into());
        };
        let display = Surface { screen, size };
        let output = match mode {
            Display::DirectRgb565 { .. } => Output::Direct,
            Display::RotatedXrgb8888 => Output::Converted {
                logical: vec![0; size.0 as usize * size.1 as usize],
                scanout: RotatedXrgb8888::default(),
            },
            Display::MiGfx => Output::Accelerated(super::gfx::Presenter::open()?),
        };
        Ok(Self {
            output,
            display,
            timing: None,
        })
    }

    pub fn profile(&mut self) {
        self.timing = Some(super::bench::Timing::new());
    }

    pub fn finish(&mut self, report: bool) -> AppResult<()> {
        if let Output::Accelerated(native) = &mut self.output {
            native.finish(report)?;
        } else if report && let Some(timing) = self.timing.take() {
            timing.report();
        }
        Ok(())
    }

    // Dummy SDL only: a retained redraw must repaint the display without
    // touching the compositing buffer. Clear both to catch a skipped draw too.
    pub fn clear_smoke_buffers(&mut self) -> AppResult<()> {
        let Output::Converted { logical, .. } = &mut self.output else {
            return Err("Expected converted display".into());
        };
        logical.fill(0);
        self.display.with_pixels(|pixels: &mut [u32], _| {
            pixels.fill(0);
            Ok(())
        })
    }

    pub fn check_streamed_scanout(&mut self) -> AppResult<()> {
        let Output::Converted { logical, .. } = &self.output else {
            return Err("Expected converted display".into());
        };
        if logical.iter().any(|&p| p != 0) {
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
}

impl SoftwareOutput for Video {
    fn present<M>(&mut self, frame: SoftwareFrame<'_, M>, before: impl FnOnce()) -> AppResult<()> {
        if frame.size != self.display.size {
            return Err("Frame size differs from display mode".into());
        }
        let start = self.timing.as_ref().map(|_| Instant::now());
        let width = self.display.size.0 as usize;
        let drawn = match &mut self.output {
            Output::Direct => {
                self.display
                    .with_pixels(|pixels, stride| frame.draw(pixels, stride))?;
                start.map(|_| Instant::now())
            }
            Output::Converted { logical, scanout } => {
                let prepared = frame.prepare_rotated(logical)?;
                let streaming = prepared.streaming();
                let composed = start.filter(|_| !streaming).map(|_| Instant::now());
                self.display
                    .with_pixels(|pixels, stride| prepared.write(scanout, pixels, stride))?;
                // A streamed draw includes the lock, scaling and conversion.
                composed.or_else(|| start.map(|_| Instant::now()))
            }
            Output::Accelerated(native) => {
                let timing = frame.timing;
                frame.draw(native.pixels()?, width)?;
                let drawn = start.map(|_| Instant::now());
                before();
                let times = start.zip(drawn).zip(timing).map(|((start, drawn), frame)| {
                    super::gfx::Submission {
                        frame,
                        start,
                        drawn,
                        queued: Instant::now(),
                    }
                });
                return native.submit(times);
            }
        };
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

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: Surface owns SDL exclusively. The host joins playback first.
        unsafe { mini_quit() };
        ACTIVE.store(false, Ordering::Release);
    }
}
