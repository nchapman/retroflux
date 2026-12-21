//! SDL 1.2 owns one global video mode. Never retain pixels across a flip.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use retroflux_frontend::AppResult;

use super::Device;

unsafe extern "C" {
    fn mini_open(width: c_int, height: c_int, use_32bit: c_int) -> *mut c_void;
    fn mini_lock(screen: *mut c_void, width: c_int, height: c_int, stride: *mut c_int) -> *mut u16;
    fn mini_unlock(screen: *mut c_void);
    fn mini_check_scanout() -> c_int;
    fn mini_poll(key: *mut c_int) -> c_int;
    fn mini_tap(key: c_int) -> c_int;
    fn SDL_GetError() -> *mut c_char;
    fn mini_flip(screen: *mut c_void) -> c_int;
    fn mini_close(screen: *mut c_void);
    fn SDL_Quit();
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

pub struct Video {
    screen: NonNull<c_void>,
    size: (u32, u32),
}

impl Video {
    pub fn open(device: Device) -> AppResult<Self> {
        if ACTIVE.swap(true, Ordering::Acquire) {
            return Err("SDL video is already open".into());
        }
        let size = device.size();
        // SAFETY: Exclusive video initialization, with a known panel mode.
        let screen = unsafe { mini_open(size.0 as i32, size.1 as i32, device.onion.into()) };
        let Some(screen) = NonNull::new(screen) else {
            let message = error();
            // SAFETY: No other SDL owner can be active, even on partial init.
            unsafe { SDL_Quit() };
            ACTIVE.store(false, Ordering::Release);
            return Err(message.into());
        };
        Ok(Self { screen, size })
    }

    pub fn check_scanout(&self) -> AppResult<()> {
        // SAFETY: Called on the video thread after unlocking the surface.
        if unsafe { mini_check_scanout() } < 0 {
            return Err(error().into());
        }
        Ok(())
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

    pub fn present(
        &mut self,
        draw: impl FnOnce(&mut [u16], usize) -> AppResult<()>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        struct Lock(NonNull<c_void>);
        impl Drop for Lock {
            fn drop(&mut self) {
                // SAFETY: Created exactly once per successful mini_lock.
                unsafe { mini_unlock(self.0.as_ptr()) };
            }
        }
        let (w, h) = self.size;
        let screen = self.screen.as_ptr();
        let mut stride = 0;
        // SAFETY: Unique live SDL screen; the shim verifies size, pitch, format and alignment.
        let pixels = unsafe { mini_lock(screen, w as i32, h as i32, &mut stride) };
        if pixels.is_null() {
            return Err(error().into());
        }
        let lock = Lock(self.screen);
        let stride = stride as usize;
        let len = (h as usize - 1) * stride + w as usize;
        // SAFETY: The locked software surface has h rows, pitch at most u16::MAX
        // bytes and h <= 560. No borrow can escape the closure or span a flip.
        let buffer = unsafe { std::slice::from_raw_parts_mut(pixels, len) };
        draw(buffer, stride)?;
        drop(lock);
        before();
        // SAFETY: The surface is unlocked and remains owned by SDL.
        if unsafe { mini_flip(screen) } < 0 {
            return Err(error().into());
        }
        Ok(())
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: Video is the unique SDL owner. The host joins playback first.
        unsafe { mini_close(self.screen.as_ptr()) };
        ACTIVE.store(false, Ordering::Release);
    }
}
