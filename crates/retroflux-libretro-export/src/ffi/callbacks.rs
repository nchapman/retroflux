use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Device, InputSource, PixelFormat, StereoSample, VideoFrame,
    VideoSink,
};
use retroflux_sdk::{CoreError, CoreOption, Emulator, NativeSession};

use crate::sys;

// Populated only by Export::register. All calls below are synchronous on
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
}

impl Callbacks {
    pub fn support_no_game(&self) -> bool {
        self.environment.is_some_and(|env| {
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

    pub fn register_options(&mut self, options: &[CoreOption]) {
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

    pub fn read_options<E: Emulator>(
        &self,
        session: &mut NativeSession<E>,
    ) -> Result<(), CoreError> {
        let Some(env) = self.environment else {
            return Ok(());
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
                session.set_option(option.key, selection)?;
            }
        }
        Ok(())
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

    pub fn shutdown(&mut self) {
        if let Some(env) = self.environment.take() {
            // SAFETY: SHUTDOWN takes no payload. Signal it only once.
            unsafe { env(sys::RETRO_ENVIRONMENT_SHUTDOWN, ptr::null_mut()) };
        }
    }
}

pub(super) struct Bridge<'a> {
    pub cb: &'a Callbacks,
    pub format: PixelFormat,
    pub av: AvInfo,
    pub disconnected: &'a HashSet<u32>,
    pub failed: &'a AtomicBool,
}

impl AvSink for &Bridge<'_> {
    fn configure(&mut self, info: AvInfo) -> bool {
        // The frontend obtains the initial configuration via get_system_av_info.
        !self.failed.load(Relaxed) && self.av == info
    }
}

impl InputSource for &Bridge<'_> {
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
        if self.failed.load(Relaxed)
            || control.device != Device::Joypad
            || self.disconnected.contains(&port)
        {
            return 0;
        }
        let Some(input) = self.cb.input else {
            self.failed.store(true, Relaxed);
            return 0;
        };
        // SAFETY: live callback, scalar joypad coordinates only.
        let value = unsafe { input(port, sys::RETRO_DEVICE_JOYPAD, control.index, control.id) };
        trace!(
            "input port={port} device={} index={} id={} value={value}",
            sys::RETRO_DEVICE_JOYPAD,
            control.index,
            control.id
        );
        value
    }
}

impl VideoSink for &Bridge<'_> {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        if self.failed.load(Relaxed) {
            return;
        }
        if let Some(video) = self.cb.video
            && frame.format == self.format
            && frame.width == self.av.geometry.width
            && frame.height == self.av.geometry.height
        {
            // SAFETY: SDK packed rows remain borrowed through this synchronous call.
            unsafe {
                video(
                    frame.data.as_ptr().cast(),
                    frame.width,
                    frame.height,
                    frame.pitch,
                )
            };
            trace!(
                "video format={} width={} height={} pitch={} duplicate=false",
                super::oracle::format_name(frame.format),
                frame.width,
                frame.height,
                frame.pitch
            );
        } else {
            self.failed.store(true, Relaxed);
        }
    }

    fn repeat_frame(&mut self) -> bool {
        false
    }
}

impl AudioSink for &Bridge<'_> {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        if samples.is_empty() || self.failed.load(Relaxed) {
            return 0;
        }
        if let Some(batch) = self.cb.batch {
            // StereoSample has Rust layout. Interleave explicitly, counting frames.
            let data: Vec<_> = samples.iter().flat_map(|s| [s.left, s.right]).collect();
            // SAFETY: data holds two contiguous i16s per frame until return.
            let consumed = unsafe { batch(data.as_ptr(), samples.len()) };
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
