//! Scoped, synchronous routing for libretro's context-free callbacks.

use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use retroflux_core::{Control, Device, Host, PixelFormat, RumbleMotor, StereoSample, VideoFrame};
use retroflux_libretro_sys::*;

use super::{environment::Environment, rumble};
use crate::CoreError;

// Only the thread executing a core call can see its stack-local route. Other
// threads can only signal failure, except for scalar rumble mailbox writes.
thread_local! {
    static ACTIVE: Cell<*mut ()> = const { Cell::new(ptr::null_mut()) };
}
static UNROUTED: AtomicBool = AtomicBool::new(false);

struct Route<'call, 'services> {
    env: &'call mut Environment,
    host: Option<&'call mut Host<'services>>,
    running: bool,
    failure: Option<&'static str>,
    step_failed: bool,
}

struct ClearRoute;
impl Drop for ClearRoute {
    fn drop(&mut self) {
        ACTIVE.set(ptr::null_mut());
    }
}

pub(super) fn check_thread() -> Result<(), CoreError> {
    if UNROUTED.swap(false, Ordering::AcqRel) {
        Err(CoreError::Callback(
            "off-thread, nested or out-of-scope callback",
        ))
    } else {
        Ok(())
    }
}

/// Defer core-requested display updates until retro_run returns. The visibility
/// callback gets a fresh route, not a reentrant borrow of the running core.
pub(super) fn run<T>(
    env: &mut Environment,
    mut host: Option<&mut Host<'_>>,
    call: impl FnOnce() -> T,
) -> Result<T, CoreError> {
    let result = invoke(env, host.as_deref_mut(), true, call)?;
    if env.options.display_pending && !env.shutdown {
        super::options::refresh_visibility(env, host)?;
    }
    Ok(result)
}

/// Run exactly one export with no live access to the routed fields by its caller.
pub(super) fn invoke<T>(
    env: &mut Environment,
    host: Option<&mut Host<'_>>,
    running: bool,
    call: impl FnOnce() -> T,
) -> Result<T, CoreError> {
    if !ACTIVE.get().is_null() {
        return Err(CoreError::Callback("nested core operation"));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let _current = env.hardware.as_ref().map(|hw| hw.bind()).transpose()?;
    let mut route = Route {
        env,
        host,
        running,
        failure: None,
        step_failed: false,
    };
    ACTIVE.set((&raw mut route).cast());
    let guard = ClearRoute;
    let result = call();
    // Use the same panic and reentrancy boundary as synchronous callbacks.
    dispatch((), |r| {
        if let (Some(mailbox), Some(host)) = (&r.env.input.rumble, &mut r.host) {
            mailbox.drain(host.av);
        }
        Ok(())
    });
    drop(guard);
    check_thread()?;
    match route.failure {
        Some(reason) => Err(CoreError::Callback(reason)),
        None if route.step_failed => Err(CoreError::Callback("exported emulator step failed")),
        None => Ok(result),
    }
}

type Response<T> = Result<T, &'static str>;

fn dispatch<T: Copy>(fallback: T, action: impl FnOnce(&mut Route<'_, '_>) -> Response<T>) -> T {
    // Remove the pointer before borrowing, including while a host method or a
    // panic hook is running. Recursive callbacks therefore cannot alias it.
    let raw = ACTIVE.take();
    if raw.is_null() {
        UNROUTED.store(true, Ordering::Release);
        return fallback;
    }
    // SAFETY: Only invoke installs a pointer, on this thread, and clears it before
    // the stack frame expires. No borrow or value in T can escape from the route:
    // dispatch's closure is lifetime-generic and returns only ABI scalar values.
    let route = unsafe { &mut *raw.cast::<Route<'_, '_>>() };
    let result = if route.failure.is_some() || UNROUTED.load(Ordering::Acquire) {
        fallback
    } else {
        match catch_unwind(AssertUnwindSafe(|| action(route))) {
            Ok(Ok(value)) => value,
            Ok(Err(reason)) => {
                route.failure = Some(reason);
                fallback
            }
            Err(payload) => {
                // Even dropping a user-provided panic payload can panic again.
                std::mem::forget(payload);
                route.failure = Some("host panicked during callback");
                fallback
            }
        }
    };
    ACTIVE.set(raw);
    result
}

pub(super) unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    dispatch(false, |r| {
        let accepted = if cmd == RETROFLUX_ENVIRONMENT_STEP_FAILED {
            // Keep routing motor stops and SHUTDOWN until retro_run returns.
            if !r.running || !data.is_null() {
                return Ok(false);
            }
            r.step_failed = true;
            true
        } else {
            // SAFETY: open requires a valid argument for the command, used synchronously.
            unsafe { r.env.command(r.host.as_deref_mut(), r.running, cmd, data) }
        };
        if let Some(report) = &mut r.env.report {
            report.command(cmd, accepted);
        }
        Ok(accepted)
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) unsafe extern "C" fn framebuffer() -> usize {
    dispatch(0, |r| {
        Ok(r.env.hardware.as_ref().map_or(0, |hw| hw.framebuffer()))
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) unsafe extern "C" fn proc_address(
    symbol: *const std::ffi::c_char,
) -> retro_proc_address_t {
    dispatch(None, |r| {
        if symbol.is_null() {
            return Ok(None);
        }
        // SAFETY: The core supplies a NUL-terminated GL symbol for this call.
        let symbol = unsafe { std::ffi::CStr::from_ptr(symbol) };
        Ok(r.env
            .hardware
            .as_ref()
            .and_then(|hw| hw.proc_address(symbol)))
    })
}

pub(super) unsafe extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    dispatch((), |r| {
        let Some(host) = &mut r.host else {
            return Ok(());
        };
        if data.is_null() {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Some(hw) = &r.env.hardware {
                hw.repeat()?;
            }
            // Some cores send NULL while booting, even before GET_CAN_DUPE.
            // With no pixels on this timeline this is a skipped update, not
            // permission to present an old image retained by the sink.
            if !r.env.has_video && r.running {
                return Ok(());
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(window) = &r.env.native
                && r.env.has_video
                && r.env.can_dupe
            {
                window.submitted();
                // Wayland retains the last committed buffer. The Vulkan repeat
                // above still consumes commands and signals the core semaphore.
                if let Some(report) = &mut r.env.report {
                    report.repeats += 1;
                }
                return Ok(());
            }
            return if r.env.has_video && r.env.can_dupe && host.video.repeat_frame() {
                if let Some(report) = &mut r.env.report {
                    report.repeats += 1;
                }
                Ok(())
            } else {
                Err("unavailable or unnegotiated duplicate frame")
            };
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if data.addr() == usize::MAX
            && let Some(hw) = &mut r.env.hardware
        {
            if !r.running
                || r.env.av.is_none_or(|av| {
                    width > av.geometry.max_width || height > av.geometry.max_height
                })
            {
                return Err("invalid hardware frame");
            }
            let start = r.env.report.as_ref().map(|_| std::time::Instant::now());
            #[cfg(all(target_os = "linux", feature = "gles"))]
            if let Some(frame) = hw.gles_frame(width, height)? {
                if !host.video.submit_external(&frame) {
                    return Err("sink rejected shared GLES texture");
                }
                if let Some(report) = &mut r.env.report {
                    report.transfer_time += start.expect("timed hardware frame").elapsed();
                    report.gpu_frames += 1;
                    report.video += 1;
                }
                r.env.has_video = true;
                return Ok(());
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(window) = &r.env.native {
                let geometry = r.env.av.expect("checked hardware geometry").geometry;
                let aspect = if geometry.aspect_ratio > 0.0 {
                    geometry.aspect_ratio
                } else {
                    geometry.base_width as f32 / geometry.base_height as f32
                };
                window.set_rotation(r.env.rotation);
                hw.present_native(width, height, Some(aspect))
                    .map_err(|error| {
                        eprintln!("Hardware video: {error}");
                        "native presentation failed"
                    })?;
                window.submitted();
                if let Some(report) = &mut r.env.report {
                    report.transfer_time += start.expect("timed hardware frame").elapsed();
                    report.gpu_frames += 1;
                    report.video += 1;
                }
                r.env.has_video = true;
                return Ok(());
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            let external = hw.render(width, height).unwrap_or_else(|error| {
                eprintln!("Hardware video: {error}");
                None
            });
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            let shared = external
                .as_ref()
                .is_some_and(|frame| host.video.submit_external(frame));
            #[cfg(not(all(target_os = "linux", feature = "gpu")))]
            let shared = false;
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if !shared && r.env.require_gpu {
                return Err("required GPU frame transfer unavailable");
            }
            // Only untransferred frames can finish here. Even a declined
            // display lease has queued the source work; never resubmit it or
            // treat that asynchronous handoff as synchronous completion.
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            let untransferred = external.is_none();
            #[cfg(not(all(target_os = "linux", feature = "gpu")))]
            let untransferred = true;
            // Compatibility probes intentionally exercise the full transfer.
            if untransferred && r.env.report.is_none() && host.video.accepts_without_pixels() {
                hw.finish_without_pixels(width, height)?;
                host.video.submit_without_pixels();
                r.env.has_video = true;
                return Ok(());
            }
            if !shared {
                let scratch = &mut r.env.video_scratch;
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                if let Some(frame) = external {
                    // The Vulkan source may have returned to the core already.
                    // A declining sink must read the display lease, not the source.
                    let rgba = frame.pixels().ok_or("GPU capture failed")?;
                    scratch.clear();
                    for &[r, g, b, _] in rgba.as_chunks::<4>().0 {
                        scratch
                            .extend_from_slice(&u32::from_be_bytes([255, r, g, b]).to_ne_bytes());
                    }
                } else {
                    hw.read(width, height, scratch)?;
                }
                #[cfg(not(all(target_os = "linux", feature = "gpu")))]
                hw.read(width, height, scratch)?;
                host.video.submit_frame(VideoFrame {
                    data: &r.env.video_scratch,
                    width,
                    height,
                    pitch: width as usize * 4,
                    format: PixelFormat::Xrgb8888,
                });
            }
            if let Some(report) = &mut r.env.report {
                report.transfer_time += start.expect("timed hardware frame").elapsed();
                report.gpu_frames += u64::from(shared);
                report.readbacks += u64::from(!shared);
                report.video += 1;
            }
            r.env.has_video = true;
            return Ok(());
        }
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if r.env.native.is_some() {
            return Err("native presentation requires hardware frames");
        }
        if data.addr() == usize::MAX
            || width == 0
            || height == 0
            || r.env
                .av
                .is_some_and(|av| width > av.geometry.max_width || height > av.geometry.max_height)
        {
            return Err("invalid software frame dimensions or hardware buffer");
        }
        let format = r.env.format;
        let bpp = if format == PixelFormat::Xrgb8888 {
            4
        } else {
            2
        };
        let row = (width as usize)
            .checked_mul(bpp)
            .ok_or("video row overflow")?;
        let len = pitch
            .checked_mul(height as usize - 1)
            .and_then(|n| n.checked_add(row))
            .filter(|&n| pitch >= row && n <= 256 * 1024 * 1024)
            .ok_or("invalid or oversized video buffer")?;
        if let Some(report) = &mut r.env.report {
            report.video += 1;
        }
        let pixels = if row == pitch {
            // SAFETY: For packed video the validated rows are contiguous and readable
            // under the core contract for the duration of this callback.
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }
        } else {
            // Padding may be uninitialized. Preserve pitch without reading the gaps
            // or assuming there is any trailing padding after the final pixel.
            let scratch = &mut r.env.video_scratch;
            if scratch.len() < len {
                scratch.resize(len, 0);
            }
            for (i, dest) in scratch[..len].chunks_mut(pitch).enumerate() {
                // SAFETY: Each visible row is readable by contract; offsets and row
                // length were checked above. The scratch buffer cannot alias the source.
                unsafe {
                    ptr::copy_nonoverlapping(
                        data.cast::<u8>().add(i * pitch),
                        dest.as_mut_ptr(),
                        row,
                    )
                };
            }
            &scratch[..len]
        };
        host.video.submit_frame(VideoFrame {
            data: pixels,
            width,
            height,
            pitch,
            format,
        });
        r.env.has_video = true;
        Ok(())
    });
}

pub(super) unsafe extern "C" fn audio(left: i16, right: i16) {
    dispatch((), |r| {
        if let Some(host) = &mut r.host
            && host.audio.write_samples(&[StereoSample { left, right }]) != 1
        {
            return Err("audio sink rejected a sample");
        }
        if r.host.is_some()
            && let Some(report) = &mut r.env.report
        {
            report.samples += 1;
        }
        Ok(())
    });
}

pub(super) unsafe extern "C" fn audio_batch(data: *const i16, frames: usize) -> usize {
    dispatch(0, |r| {
        let Some(host) = &mut r.host else {
            return Ok(0);
        };
        if frames == 0 {
            return Ok(0);
        }
        if data.is_null() || !data.is_aligned() || frames > isize::MAX as usize / 4 {
            return Err("invalid interleaved audio buffer");
        }
        // SAFETY: The caller supplies frames pairs of aligned, initialized samples
        // and the byte length fits isize. Pairs have the same alignment as i16.
        let pairs = unsafe { std::slice::from_raw_parts(data.cast::<[i16; 2]>(), frames) };
        let mut total = 0;
        // Preserve the sink's existing batch boundaries and short-write semantics.
        for batch in StereoSample::from_pairs(pairs).chunks(512) {
            let accepted = host.audio.write_samples(batch);
            if accepted > batch.len() {
                return Err("invalid audio consumption count");
            }
            total += accepted;
            if accepted != batch.len() {
                break;
            }
        }
        if let Some(report) = &mut r.env.report {
            report.samples += total as u64;
        }
        Ok(total)
    })
}

pub(super) unsafe extern "C" fn set_rumble_state(
    port: u32,
    effect: retro_rumble_effect,
    strength: u16,
) -> bool {
    let motor = match effect {
        RETRO_RUMBLE_STRONG => RumbleMotor::Strong,
        RETRO_RUMBLE_WEAK => RumbleMotor::Weak,
        _ => return false,
    };
    if ACTIVE.get().is_null() {
        rumble::publish(port, motor, strength);
        // The ABI asks whether the device honored the request. A queued
        // change cannot confirm that, even when the host supports rumble.
        return false;
    }
    dispatch(false, |r| {
        let (Some(mailbox), Some(host)) = (&r.env.input.rumble, &mut r.host) else {
            return Ok(false);
        };
        // Synchronous feedback must respect the active user count too.
        if host.input.max_users().is_some_and(|limit| port >= limit) {
            return Ok(false);
        }
        mailbox.supersede(port, motor);
        Ok(host.av.set_rumble(port, motor, strength))
    })
}

pub(super) unsafe extern "C" fn poll() {
    dispatch((), |r| {
        if let Some(host) = &mut r.host {
            if let Some(report) = &mut r.env.report {
                report.polls += 1;
            }
            host.input.poll();
        }
        Ok(())
    });
}

pub(super) unsafe extern "C" fn input(port: u32, device: u32, index: u32, id: u32) -> i16 {
    dispatch(0, |r| {
        let Some(host) = &mut r.host else {
            return Ok(0);
        };
        if let Some(report) = &mut r.env.report {
            report.input(device, id);
        }
        let device = match device {
            RETRO_DEVICE_JOYPAD => Device::Joypad,
            RETRO_DEVICE_ANALOG => Device::Analog,
            RETRO_DEVICE_MOUSE => Device::Mouse,
            RETRO_DEVICE_KEYBOARD => Device::Keyboard,
            RETRO_DEVICE_POINTER => Device::Pointer,
            RETRO_DEVICE_LIGHTGUN => Device::LightGun,
            _ => return Ok(0),
        };
        if device == Device::Joypad && id == RETRO_DEVICE_ID_JOYPAD_MASK {
            return Ok(if index == 0 {
                host.input.joypad(port).0 as i16
            } else {
                0
            });
        }
        Ok(host.input.state(port, Control { device, index, id }))
    })
}
