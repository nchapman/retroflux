use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Device, InputSource, PixelFormat, RumbleMotor,
    StereoSample, VideoFrame, VideoSink,
};
use retroflux_sdk::{CoreOption, Emulator};

use super::hardware::Hardware;
use crate::{VideoGeometry, sys};

// RetroArch 69a4f0e runloop.c:2704 can synchronously restart video drivers.
// Lend the binding, never the borrowed machine, to this thread's callbacks.
pub(super) struct AvUpdate {
    pub owner: *const AtomicBool, // identity only, never dereferenced
    pub probe: bool,
    hardware: Option<Hardware>,
    environment: sys::retro_environment_t,
    changed: bool,
}

thread_local! {
    pub(super) static AV_UPDATE: Cell<Option<AvUpdate>> = const { Cell::new(None) };
}

impl AvUpdate {
    pub fn context(&mut self, f: impl FnOnce(&mut Hardware, &Callbacks)) -> bool {
        let Some(hw) = &mut self.hardware else {
            return false;
        };
        self.changed = true;
        // Reset needs only the live environment for GET_HW_RENDER_INTERFACE.
        let cb = Callbacks {
            environment: self.environment,
            ..Default::default()
        };
        f(hw, &cb);
        true
    }
}

// Populated during registration and load. All calls below are synchronous on
// the registering thread and use callbacks that remain live through deinit.
#[derive(Default)]
pub(super) struct Callbacks {
    pub environment: sys::retro_environment_t,
    // Both the terminated table and its backing strings live through deinit.
    strings: Vec<(CString, CString)>,
    variables: Vec<sys::retro_variable>,
    pub video: sys::retro_video_refresh_t,
    pub batch: sys::retro_audio_sample_batch_t,
    pub sample: sys::retro_audio_sample_t,
    pub poll: sys::retro_input_poll_t,
    pub input: sys::retro_input_state_t,
    pub bitmasks: OnceCell<bool>,
    rumble: sys::retro_set_rumble_state_t,
    active_motors: RefCell<Vec<Motor>>,
}

struct Motor {
    port: u32,
    motor: RumbleMotor,
    stopping: bool,
}

fn effect(motor: RumbleMotor) -> sys::retro_rumble_effect {
    match motor {
        RumbleMotor::Weak => sys::RETRO_RUMBLE_WEAK,
        RumbleMotor::Strong => sys::RETRO_RUMBLE_STRONG,
    }
}

impl Callbacks {
    pub fn support_no_game(environment: sys::retro_environment_t) -> bool {
        environment.is_some_and(|env| {
            let mut supported = true;
            // SAFETY: SET_SUPPORT_NO_GAME reads a bool during registration.
            let accepted = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME,
                    ptr::from_mut(&mut supported).cast(),
                )
            };
            trace!("no_game requested=true accepted={accepted}");
            accepted
        })
    }

    pub fn register_options(&mut self, options: &[CoreOption], modern: bool) {
        let Some(env) = self.environment else { return };
        if options.is_empty() {
            return;
        }
        if self.variables.is_empty() {
            for option in options {
                let mut definition = format!("{}; {}", option.description, option.default);
                for &value in option.values {
                    if value != option.default {
                        definition.push('|');
                        definition.push_str(value);
                    }
                }
                self.strings.push((
                    CString::new(option.key).expect("NUL in option key"),
                    CString::new(definition).expect("NUL in option definition"),
                ));
            }
            self.variables
                .extend(self.strings.iter().map(|(key, value)| sys::retro_variable {
                    key: key.as_ptr(),
                    value: value.as_ptr(),
                }));
            self.variables.push(sys::retro_variable {
                key: ptr::null(),
                value: ptr::null(),
            });
        }
        if modern {
            return;
        }
        // SAFETY: SET_VARIABLES reads the terminated table without modifying it.
        unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_VARIABLES,
                self.variables.as_ptr().cast_mut().cast(),
            )
        };
    }

    pub fn options_updated(&self) -> bool {
        !self.variables.is_empty()
            && self.environment.is_some_and(|env| {
                let mut updated = false;
                // SAFETY: GET_VARIABLE_UPDATE writes one bool synchronously.
                let supported = unsafe {
                    env(
                        sys::RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE,
                        ptr::from_mut(&mut updated).cast(),
                    )
                };
                supported && updated
            })
    }

    pub fn read_options<E: Emulator>(&self, live: bool) -> Vec<(&'static str, &'static str)> {
        let mut choices = Vec::new();
        let Some(env) = self.environment else {
            return choices;
        };
        for (option, (key, _)) in E::OPTIONS.iter().zip(&self.strings) {
            let mut query = sys::retro_variable {
                key: key.as_ptr(),
                value: ptr::null(),
            };
            // SAFETY: GET_VARIABLE reads our live key and writes query.value.
            let supported = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_GET_VARIABLE,
                    ptr::from_mut(&mut query).cast(),
                )
            };
            if supported && !query.value.is_null() {
                // SAFETY: frontend guarantees a readable C string until the next query.
                let value = unsafe { CStr::from_ptr(query.value) };
                let selection = option
                    .values
                    .iter()
                    .copied()
                    .find(|choice| choice.as_bytes() == value.to_bytes())
                    .unwrap_or(option.default);
                // Read even startup-only keys: GET_VARIABLE acknowledges the
                // frontend's global update flag (RetroArch 4e439082, runloop.c).
                if !live || !option.startup_only {
                    choices.push((option.key, selection));
                }
            }
        }
        choices
    }

    pub fn negotiate(&self, format: PixelFormat) -> bool {
        let mut pixel = match format {
            PixelFormat::Xrgb1555 => return true, // The ABI default.
            PixelFormat::Rgb565 => sys::RETRO_PIXEL_FORMAT_RGB565,
            PixelFormat::Xrgb8888 => sys::RETRO_PIXEL_FORMAT_XRGB8888,
        };
        self.environment.is_some_and(|env| {
            // SAFETY: SET_PIXEL_FORMAT reads a retro_pixel_format during load.
            let accepted = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
                    ptr::from_mut(&mut pixel).cast(),
                )
            };
            trace!(
                "pixel requested={} accepted={accepted}",
                super::oracle::format_name(format)
            );
            accepted
        })
    }

    pub fn negotiate_rumble(&mut self) {
        let Some(env) = self.environment else { return };
        let mut interface = sys::retro_rumble_interface {
            set_rumble_state: None,
        };
        // SAFETY: GET_RUMBLE_INTERFACE writes one live interface during load.
        if unsafe {
            env(
                sys::RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE,
                ptr::from_mut(&mut interface).cast(),
            )
        } {
            self.rumble = interface.set_rumble_state;
        }
    }

    pub fn stop_rumble(&mut self, port: Option<u32>) {
        let Some(set) = self.rumble else { return };
        self.active_motors.get_mut().retain_mut(|active| {
            if port.is_some_and(|port| port != active.port) {
                return true;
            }
            // Even a rejected stop can reach the device. Invalidate the
            // cached start but retain the cleanup obligation.
            active.stopping = true;
            // Retry rejected stops at the next boundary while the interface is live.
            // SAFETY: owner-thread callback with scalar arguments, valid through deinit.
            !unsafe { set(active.port, effect(active.motor), 0) }
        });
    }

    pub fn release_rumble(&mut self) {
        self.stop_rumble(None);
        self.rumble = None;
        self.active_motors.get_mut().clear();
    }

    pub fn step_failed(&self) {
        if let Some(env) = self.environment {
            // RetroArch 69a4f0e runloop.c treats SHUTDOWN as a stop without
            // an error status. Always send it even if this extension is refused.
            // SAFETY: The marker takes no payload and runs inside retro_run.
            unsafe { env(sys::RETROFLUX_ENVIRONMENT_STEP_FAILED, ptr::null_mut()) };
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_rumble(None);
        if let Some(env) = self.environment.take() {
            // SAFETY: SHUTDOWN takes no payload. Signal it only once.
            unsafe { env(sys::RETRO_ENVIRONMENT_SHUTDOWN, ptr::null_mut()) };
        }
    }
}

pub(super) struct Bridge<'a> {
    pub cb: &'a Callbacks,
    pub hardware: RefCell<&'a mut Option<Hardware>>,
    pub interrupted: Cell<bool>,
    pub format: Option<PixelFormat>,
    pub av: &'a Cell<AvInfo>,
    pub geometry: VideoGeometry,
    pub last_pitch: &'a Cell<Option<usize>>,
    pub can_dupe: OnceCell<bool>,
    pub disconnected: &'a HashSet<u32>,
    pub failed: &'a AtomicBool,
}

impl AvSink for &Bridge<'_> {
    fn supports_rumble(&self) -> bool {
        !self.failed.load(Relaxed) && self.cb.rumble.is_some()
    }

    fn rumble_needs_refresh(&self, port: u32, motor: RumbleMotor) -> bool {
        !self
            .cb
            .active_motors
            .borrow()
            .iter()
            .any(|active| active.port == port && active.motor == motor && !active.stopping)
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        if self.failed.load(Relaxed) || self.disconnected.contains(&port) {
            return false;
        }
        let Some(set) = self.cb.rumble else {
            return false;
        };
        // SAFETY: negotiated owner-thread callback with scalar arguments only.
        let accepted = unsafe { set(port, effect(motor), strength) };
        // RetroArch 4e439082 input_set_rumble_state_inst queues the new value
        // before reporting the previous driver result. Even an unconfirmed
        // start (or a reentrant failure) may need a stop at the next boundary.
        let mut active = self.cb.active_motors.borrow_mut();
        let matches = |m: &Motor| m.port == port && m.motor == motor;
        if let Some(i) = active.iter().position(matches) {
            if strength == 0 && accepted {
                active.remove(i);
            } else {
                active[i].stopping = strength == 0;
            }
        } else if strength != 0 {
            active.push(Motor {
                port,
                motor,
                stopping: false,
            });
        }
        accepted && !self.failed.load(Relaxed)
    }

    fn configure(&mut self, info: AvInfo) -> bool {
        if self.failed.load(Relaxed) {
            return false;
        }
        // The frontend obtains the initial configuration via get_system_av_info.
        let current = self.av.get();
        if current == info {
            return true;
        }
        if !self.geometry.accepts(info) {
            return false;
        }
        if self.geometry.nominal(current) != self.geometry.nominal(info) {
            let Some(env) = self.cb.environment else {
                return false;
            };
            let mut mode = crate::geometry::system_av_info(self.geometry, info);
            let previous = crate::geometry::system_av_info(self.geometry, current);
            // A full AV update can restart RetroArch's drivers and reenter the
            // export mid-frame. Only request it when the viewport cannot suffice.
            let viewport_only = previous.geometry.max_width == mode.geometry.max_width
                && previous.geometry.max_height == mode.geometry.max_height
                && previous.timing.fps == mode.timing.fps
                && previous.timing.sample_rate == mode.timing.sample_rate;
            let (command, payload) = if viewport_only {
                (
                    sys::RETRO_ENVIRONMENT_SET_GEOMETRY,
                    ptr::from_mut(&mut mode.geometry).cast(),
                )
            } else {
                (
                    sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO,
                    ptr::from_mut(&mut mode).cast(),
                )
            };
            let previous = AV_UPDATE.replace(Some(AvUpdate {
                owner: self.failed,
                probe: !viewport_only,
                hardware: self.hardware.borrow_mut().take(),
                environment: Some(env),
                changed: false,
            }));
            // SAFETY: each command reads its corresponding live struct synchronously.
            let accepted = unsafe { env(command, payload) };
            let update = AV_UPDATE.replace(previous).expect("active AV update");
            **self.hardware.borrow_mut() = update.hardware;
            if update.changed {
                self.interrupted.set(true);
                // Even a rejected AV change can have replaced the device.
                self.last_pitch.set(None);
            }
            if !accepted || self.failed.load(Relaxed) {
                return false;
            }
        }
        // Even a local raster change needs new pixels at the exact accepted size.
        self.av.set(info);
        self.last_pitch.set(None);
        true
    }

    fn message(&mut self, text: &str, frames: u32) -> bool {
        if self.failed.load(Relaxed) {
            return false;
        }
        let (Some(env), Ok(text)) = (self.cb.environment, CString::new(text)) else {
            return false;
        };
        let mut message = sys::retro_message {
            msg: text.as_ptr(),
            frames,
        };
        // SAFETY: the message and its NUL-terminated text live through this call.
        let accepted = unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_MESSAGE,
                ptr::from_mut(&mut message).cast(),
            )
        };
        accepted && !self.failed.load(Relaxed)
    }
}

impl InputSource for &Bridge<'_> {
    fn joypad(&self, port: u32) -> retroflux_core::Joypad {
        use retroflux_core::Joypad;

        if self.failed.load(Relaxed) || self.disconnected.contains(&port) {
            return Joypad::default();
        }
        if *self.cb.bitmasks.get_or_init(|| {
            self.cb.environment.is_some_and(|env| {
                // SAFETY: The capability probe takes no payload.
                unsafe { env(sys::RETRO_ENVIRONMENT_GET_INPUT_BITMASKS, ptr::null_mut()) }
            })
        }) {
            let control = Control {
                device: Device::Joypad,
                index: 0,
                id: sys::RETRO_DEVICE_ID_JOYPAD_MASK,
            };
            Joypad(self.state(port, control) as u16)
        } else {
            Joypad::read(self, port)
        }
    }

    fn poll(&mut self) {
        if !self.failed.load(Relaxed) {
            if let Some(poll) = self.cb.poll {
                // SAFETY: live owner-thread callback, no payload.
                unsafe { poll() };
                trace!("poll");
            } else {
                self.failed.store(true, Relaxed);
            }
        }
    }

    fn state(&self, port: u32, control: Control) -> i16 {
        if self.failed.load(Relaxed) || self.disconnected.contains(&port) {
            return 0;
        }
        let Some(input) = self.cb.input else {
            self.failed.store(true, Relaxed);
            return 0;
        };
        let device = match control.device {
            Device::Joypad => sys::RETRO_DEVICE_JOYPAD,
            Device::Analog => sys::RETRO_DEVICE_ANALOG,
            Device::Mouse => sys::RETRO_DEVICE_MOUSE,
            Device::Keyboard => sys::RETRO_DEVICE_KEYBOARD,
            Device::Pointer => sys::RETRO_DEVICE_POINTER,
            Device::LightGun => sys::RETRO_DEVICE_LIGHTGUN,
        };
        // SAFETY: live callback, scalar input coordinates only.
        let value = unsafe { input(port, device, control.index, control.id) };
        trace!(
            "input port={port} device={device} index={} id={} value={value}",
            control.index, control.id
        );
        value
    }
}

pub(super) struct VideoBridge<'a> {
    pub bridge: &'a Bridge<'a>,
    pub pending: Option<(u32, u32)>,
}

impl VideoSink for VideoBridge<'_> {
    fn set_rotation(&mut self, turns: u32) -> bool {
        let Some(env) = self.bridge.cb.environment else {
            return false;
        };
        let mut rotation = turns % 4;
        // SAFETY: The registered callback borrows one unsigned integer synchronously.
        unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_ROTATION,
                (&raw mut rotation).cast(),
            )
        }
    }

    fn graphics(&mut self) -> Option<&mut dyn retroflux_core::graphics::Graphics> {
        self.bridge.hardware.borrow().as_ref()?;
        Some(self)
    }

    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        if self.bridge.failed.load(Relaxed) {
            return;
        }
        if let Some(video) = self.bridge.cb.video
            && self.bridge.hardware.borrow().is_none()
            && Some(frame.format) == self.bridge.format
            && frame.width == self.bridge.av.get().geometry.width
            && frame.height == self.bridge.av.get().geometry.height
        {
            // SAFETY: SDK pixel rows remain borrowed through this synchronous call.
            unsafe {
                video(
                    frame.data.as_ptr().cast(),
                    frame.width,
                    frame.height,
                    frame.pitch,
                )
            };
            self.bridge.last_pitch.set(Some(frame.pitch));
            trace!(
                "video format={} width={} height={} pitch={} duplicate=false",
                super::oracle::format_name(frame.format),
                frame.width,
                frame.height,
                frame.pitch
            );
        } else {
            self.bridge.failed.store(true, Relaxed);
        }
    }

    fn supports_repeat(&self) -> bool {
        if self.bridge.failed.load(Relaxed)
            || self.bridge.last_pitch.get().is_none()
            || self.bridge.cb.video.is_none()
        {
            return false;
        }
        // Probe only on demand, once even if the SDK checks before repeating.
        *self.bridge.can_dupe.get_or_init(|| {
            let Some(env) = self.bridge.cb.environment else {
                return false;
            };
            let mut supported = false;
            // SAFETY: GET_CAN_DUPE writes one bool during this call.
            let available = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_GET_CAN_DUPE,
                    ptr::from_mut(&mut supported).cast(),
                )
            };
            available && supported && !self.bridge.failed.load(Relaxed)
        })
    }

    fn repeat_frame(&mut self) -> bool {
        if !self.supports_repeat() {
            return false;
        }
        let (Some(video), Some(pitch)) = (self.bridge.cb.video, self.bridge.last_pitch.get())
        else {
            return false;
        };
        let g = self.bridge.av.get().geometry;
        if let Some(hw) = self.bridge.hardware.borrow_mut().as_mut() {
            hw.repeated();
        }
        // SAFETY: frontend accepts null to repeat the preceding frame.
        unsafe { video(ptr::null(), g.width, g.height, pitch) };
        trace!(
            "video format={} width={} height={} pitch={pitch} duplicate=true",
            if self.bridge.hardware.borrow().is_some() {
                "hardware"
            } else {
                super::oracle::format_name(self.bridge.format.unwrap())
            },
            g.width,
            g.height
        );
        !self.bridge.failed.load(Relaxed)
    }
}

impl AudioSink for &Bridge<'_> {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        if samples.is_empty() || self.failed.load(Relaxed) {
            return 0;
        }
        if let Some(batch) = self.cb.batch {
            let data = StereoSample::as_pairs(samples).as_flattened();
            // SAFETY: data holds two contiguous i16s per frame until return.
            let consumed = unsafe { batch(data.as_ptr(), samples.len()) }.min(samples.len());
            trace!("audio submitted={} consumed={consumed}", samples.len());
            return consumed;
        }
        if let Some(sample) = self.cb.sample {
            for (i, s) in samples.iter().enumerate() {
                if self.failed.load(Relaxed) {
                    trace!("audio submitted={i} consumed={i}");
                    return i;
                }
                // SAFETY: live callback with the two channels passed by value.
                unsafe { sample(s.left, s.right) };
            }
            trace!(
                "audio submitted={} consumed={}",
                samples.len(),
                samples.len()
            );
            return samples.len();
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use retroflux_core::{Geometry, graphics::Graphics};

    use super::*;

    #[test]
    fn an_interrupted_pending_target_needs_no_device_or_refresh_to_finish() {
        // FrameContext currently prevents configure after render. Exercise
        // the host boundary directly with a target drawn before teardown.
        let mut hardware = None;
        let bridge = Bridge {
            cb: &Callbacks::default(),
            hardware: RefCell::new(&mut hardware),
            interrupted: Cell::new(true),
            format: None,
            av: &Cell::new(AvInfo {
                geometry: Geometry {
                    width: 2,
                    height: 1,
                    aspect_ratio: None,
                },
                frames_per_second: 60.,
                sample_rate_hz: 0.,
            }),
            geometry: VideoGeometry::EXACT,
            last_pitch: &Cell::new(None),
            can_dupe: OnceCell::new(),
            disconnected: &HashSet::new(),
            failed: &AtomicBool::new(false),
        };
        let mut video = VideoBridge {
            bridge: &bridge,
            pending: Some((2, 1)),
        };
        video.finish().unwrap();
        assert!(video.pending.is_none());
        assert_eq!(bridge.last_pitch.get(), None);
        assert!(!video.repeat_frame());
    }
}
