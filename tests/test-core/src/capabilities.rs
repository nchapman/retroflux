//! Headless frontend probes. Callbacks trace independently of the borrowed Core.
use std::ptr;

use super::abi::*;
use super::{Core, INPUT, trace};

const JOYPAD: u32 = 1;
const TEST_PAD: u32 = (1 << 8) | JOYPAD; // RETRO_DEVICE_SUBCLASS(JOYPAD, 0)
const JOYPAD_A: u32 = 8;
const JOYPAD_MASK: u32 = 256;
const REFERENCE: i64 = 1_000_000 / 60;

pub(super) fn log_probe(callback: LogCallback) {
    const LOG_INFO: u32 = 1;
    // SAFETY: The frontend supplied this logger. Arguments match %s and %u.
    unsafe {
        callback.log.unwrap()(
            LOG_INFO,
            c"%s id=%u\n".as_ptr(),
            c"Test Pad".as_ptr(),
            TEST_PAD,
        );
    }
}

extern "C" fn frame_time(usec: i64) {
    trace(&format!("frame-time usec={usec}"));
}

extern "C" fn buffer_status(active: bool, occupancy: u32, likely: bool) {
    trace(&format!(
        "buffer active={active} occupancy={occupancy} underrun={likely}"
    ));
}

impl Core {
    pub(super) fn register_frame_time(&self) {
        let mut timing = FrameTimeCallback {
            callback: Some(frame_time),
            reference: REFERENCE,
        };
        assert!(self.request(SET_FRAME_TIME_CALLBACK, &mut timing));
    }

    pub(super) fn register_capabilities(&self) {
        let pads = [
            ControllerDescription {
                desc: c"Test Pad".as_ptr(),
                id: TEST_PAD,
            },
            ControllerDescription {
                desc: c"Joypad".as_ptr(),
                id: JOYPAD,
            },
        ];
        let mut ports: [ControllerInfo; 5] = Default::default();
        let (port_count, num_types) = if self.scenario == "capabilities" {
            (1, 1)
        } else {
            (4, 2)
        };
        for port in &mut ports[..port_count] {
            port.types = pads.as_ptr();
            port.num_types = num_types;
        }
        let mut buttons = [
            InputDescriptor {
                port: 0,
                device: JOYPAD,
                index: 0,
                id: JOYPAD_A,
                description: c"Test Button".as_ptr(),
            },
            InputDescriptor::default(),
            InputDescriptor::default(),
        ];
        if self.scenario == "descriptor-pads" {
            assert!(self.request(SET_SUPPORT_ACHIEVEMENTS, &mut false));
            buttons[1] = InputDescriptor {
                port: 1,
                ..buttons[0]
            };
        } else {
            assert!(self.request(SET_CONTROLLER_INFO, &mut ports));
        }
        assert!(self.request(SET_INPUT_DESCRIPTORS, &mut buttons));
        assert!(self.environment.unwrap()(
            GET_INPUT_BITMASKS,
            ptr::null_mut()
        ));
        let mut users = 0u32;
        assert!(self.request(GET_INPUT_MAX_USERS, &mut users));
        assert!(users > 0);
        let mut language = u32::MAX;
        assert!(self.request(GET_LANGUAGE, &mut language));
        assert_eq!(language, 0); // RETRO_LANGUAGE_ENGLISH
        let mut enabled = 0u32;
        assert!(self.request(GET_AUDIO_VIDEO_ENABLE, &mut enabled));
        assert_eq!(enabled, 1 | 2); // Video and audio

        self.register_frame_time();
        let mut audio = AudioBufferStatusCallback {
            callback: Some(buffer_status),
        };
        assert!(self.request(SET_AUDIO_BUFFER_STATUS_CALLBACK, &mut audio));
    }

    pub(super) fn trace_playback_targets(&self) {
        let mut throttle = ThrottleState {
            mode: u32::MAX,
            rate: -1.0,
        };
        let mut phase = u32::MAX;
        let mut target = 0u32;
        assert!(self.request(GET_THROTTLE_STATE, &mut throttle));
        assert!(self.request(GET_EXECUTION_PHASE, &mut phase));
        let output = self.request(GET_TARGET_SAMPLE_RATE, &mut target);
        trace(&format!(
            "throttle mode={} rate={} phase={phase} output={output} target={target}",
            throttle.mode, throttle.rate
        ));
    }

    pub(super) fn check_capabilities(&self, button: i16) {
        let mask = INPUT.get().unwrap()(0, JOYPAD, 0, JOYPAD_MASK);
        assert_eq!((mask >> JOYPAD_A) & 1, button);
        // Check two consecutive reference intervals, then a frame with neither callback.
        if self.frame == 1 {
            let mut clear = FrameTimeCallback {
                callback: None,
                reference: 0,
            };
            assert!(self.request(SET_FRAME_TIME_CALLBACK, &mut clear));
            assert!(self.environment.unwrap()(
                SET_AUDIO_BUFFER_STATUS_CALLBACK,
                ptr::null_mut()
            ));
        }
    }
}
