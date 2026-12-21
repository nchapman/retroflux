//! SDL 1.2 has a single process-wide device. The host keeps SDL alive until
//! the playback worker has joined; the worker owns the audio subsystem.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};

use retroflux_audio::{Output, Sound, StereoReader};
use retroflux_core::AvInfo;

const SDL_INIT_AUDIO: u32 = 0x10;
const AUDIO_S16SYS: u16 = if cfg!(target_endian = "little") {
    0x8010
} else {
    0x9010
};

// SDL 1.2 SDL_audio.h (including sdl12-compat on the Linux development host).
#[repr(C)]
#[derive(Clone, Copy)]
struct AudioSpec {
    freq: c_int,
    format: u16,
    channels: u8,
    silence: u8,
    samples: u16,
    padding: u16,
    size: u32,
    callback: Option<unsafe extern "C" fn(*mut c_void, *mut u8, c_int)>,
    userdata: *mut c_void,
}

unsafe extern "C" {
    fn SDL_InitSubSystem(flags: u32) -> c_int;
    fn SDL_QuitSubSystem(flags: u32);
    fn SDL_OpenAudio(desired: *mut AudioSpec, obtained: *mut AudioSpec) -> c_int;
    fn SDL_LockAudio();
    fn SDL_UnlockAudio();
    fn SDL_PauseAudio(pause: c_int);
    fn SDL_CloseAudio();
}

static IN_USE: AtomicBool = AtomicBool::new(false);
static PLAYED: AtomicBool = AtomicBool::new(false);

/// Latched for the smoke check, even after pause closes the stream. Priming
/// callbacks that only emitted silence don't count.
pub fn played() -> bool {
    PLAYED.load(Ordering::Relaxed)
}

pub fn open(mode: AvInfo, volume: u8, device: super::Device) -> Option<Sound> {
    // On the Plus under Onion, 32 ms repeatedly starved the SDL callback.
    // 48 ms still had an occasional underrun in repeated GB cold starts.
    let latency_ms = if device.onion { 64 } else { 32 };
    match start(mode, volume, latency_ms) {
        Ok(output) => Some(Sound::new(output, mode)),
        Err(error) => {
            eprintln!("Retroflux: audio unavailable, continuing muted: {error}");
            None
        }
    }
}

struct Stream {
    reader: *mut Option<StereoReader>,
    opened: bool,
}

// SAFETY: The pointer owns a boxed Send reader. Only SDL uses it during
// playback, and close joins the callback thread before reclaiming the box.
unsafe impl Send for Stream {}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: IN_USE grants this stream exclusive device ownership. SDL
        // starts paused, so this also handles failures before unpausing.
        unsafe {
            if self.opened {
                SDL_PauseAudio(1);
                SDL_CloseAudio();
            }
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            drop(Box::from_raw(self.reader));
        }
        IN_USE.store(false, Ordering::Release);
    }
}

fn start(mode: AvInfo, volume: u8, latency_ms: u32) -> Result<Output, Box<dyn std::error::Error>> {
    if IN_USE.swap(true, Ordering::Acquire) {
        return Err("SDL audio is already in use".into());
    }
    let mut stream = Stream {
        reader: Box::into_raw(Box::new(None)),
        opened: false,
    };
    let mut desired = AudioSpec {
        freq: 48_000,
        format: AUDIO_S16SYS,
        channels: 2,
        silence: 0,
        samples: 512,
        padding: 0,
        size: 0,
        callback: Some(callback),
        userdata: stream.reader.cast(),
    };
    let mut obtained = desired;
    // SAFETY: The host has initialized SDL. Both specs are writable and the
    // userdata allocation stays fixed until after SDL_CloseAudio returns.
    unsafe {
        if SDL_InitSubSystem(SDL_INIT_AUDIO) < 0 || SDL_OpenAudio(&mut desired, &mut obtained) < 0 {
            return Err(super::sdl::error().into());
        }
    }
    stream.opened = true;
    if obtained.format != AUDIO_S16SYS
        || obtained.channels != 2
        || obtained.size != u32::from(obtained.samples) * 4
    {
        return Err("SDL did not provide native S16 stereo".into());
    }
    let input = if mode.sample_rate_hz == 0.0 {
        48_000.0
    } else {
        mode.sample_rate_hz
    };
    Output::custom(
        input,
        obtained.freq.try_into()?,
        latency_ms,
        volume,
        usize::from(obtained.samples),
        move |reader| {
            // SAFETY: Publish under the callback mutex: on SDL 1.2 the
            // pause flag alone is not a memory barrier. After unpausing only
            // the callback touches the reader until close joins it.
            unsafe {
                SDL_LockAudio();
                *stream.reader = Some(reader);
                SDL_UnlockAudio();
                SDL_PauseAudio(0);
            }
            stream
        },
    )
}

unsafe extern "C" fn callback(userdata: *mut c_void, bytes: *mut u8, len: c_int) {
    if len <= 0 || bytes.is_null() {
        return;
    }
    let len = len as usize;
    if !len.is_multiple_of(4) || !bytes.cast::<i16>().is_aligned() {
        // SAFETY: SDL supplies len writable bytes, even for a malformed frame.
        unsafe { bytes.write_bytes(0, len) };
        return;
    }
    // SAFETY: SDL serializes callbacks on the live reader and supplies an
    // exclusive, initialized buffer for the call. Format and alignment were checked.
    let (reader, samples) = unsafe {
        (
            &mut *userdata.cast::<Option<StereoReader>>(),
            std::slice::from_raw_parts_mut(bytes.cast::<i16>(), len / 2),
        )
    };
    if let Some(reader) = reader {
        reader.render(samples);
        if !played() && samples.iter().any(|&sample| sample != 0) {
            PLAYED.store(true, Ordering::Relaxed);
        }
    } else {
        samples.fill(0);
    }
}
