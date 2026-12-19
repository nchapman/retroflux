use retroflux_core::{
    AudioSink, AvInfo, AvSink, Button, Control, InputSource, Joypad, RumbleMotor, StereoSample,
    VideoFrame, VideoSink,
};

struct MinimalHost;

impl AvSink for MinimalHost {
    fn configure(&mut self, info: AvInfo) -> bool {
        info.is_valid()
    }
}

impl VideoSink for MinimalHost {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {}
}

impl AudioSink for MinimalHost {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

impl InputSource for MinimalHost {
    fn poll(&mut self) {}

    fn state(&self, port: u32, control: Control) -> i16 {
        if port == 2 && (control == Button::B.control() || control == Button::R3.control()) {
            -1
        } else {
            0
        }
    }
}

#[test]
fn minimal_host_does_not_promise_optional_services() {
    let mut host = MinimalHost;
    assert!(!host.supports_rumble());
    assert!(!host.set_rumble(0, RumbleMotor::Weak, u16::MAX));
    assert!(!host.message("Paused", 60));
    assert!(!host.supports_repeat());
    assert!(!host.repeat_frame());
    assert!(!host.submit_external(&42));
    assert!(host.buffer().is_none());
    assert!(host.supported_devices().is_empty());
    assert_eq!(host.max_users(), None);
}

#[test]
fn fallback_joypad_packs_nonzero_states_on_only_the_requested_port() {
    assert_eq!(MinimalHost.joypad(2), Joypad(0x8001));
    assert_eq!(MinimalHost.joypad(0), Joypad(0));
}
