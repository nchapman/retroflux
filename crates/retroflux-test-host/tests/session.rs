use retroflux_core::{AudioSink, Host, PixelFormat, Session};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, NativeSession, Pixels,
    Step, StereoSample,
};
use retroflux_test_host::TestHost;

/// A content-required, single-frame core for exercising session boundaries.
struct OneShot {
    width: u32,
}

impl Emulator for OneShot {
    const INFO: CoreInfo = CoreInfo {
        name: "OneShot",
        version: "1",
        extensions: &["shot"],
        supports_no_content: false,
    };

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        let Content::Bytes(bytes) = content else {
            panic!("missing content should have been rejected before loading");
        };
        Ok(Self {
            width: if bytes.is_empty() { 0 } else { 1 },
        })
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: self.width,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.0,
            sample_rate_hz: 48_000.0,
        }
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.write_audio(&[StereoSample { left: 0, right: 1 }])?;
        frame.present(Pixels::Xrgb8888(&[[0x00123456]]));
        Ok(Step::Shutdown)
    }

    fn reset(&mut self) {}
}

#[test]
fn required_content_is_checked_before_calling_the_core() {
    assert!(TestHost::<OneShot>::load(Content::None).is_err());
}

#[test]
fn rejected_configuration_ends_the_session_before_output() {
    let mut host = TestHost::<OneShot>::load(Content::Bytes(&[])).unwrap();
    assert!(host.run_frames(1).is_err());
    assert!(host.reset().is_err());
    assert!(host.audio.samples().is_empty());
    assert_eq!(host.video.presentations(), 0);
}

#[test]
fn shutdown_keeps_the_last_frame_and_prevents_further_execution() {
    let mut host = TestHost::<OneShot>::load(Content::Bytes(&[1])).unwrap();
    assert_eq!(host.run_frames(10).unwrap(), Step::Shutdown);
    assert!(host.run_frames(1).is_err());
    assert!(host.reset().is_err());
    assert_eq!(host.video.presentations(), 1);
    let frame = host.video.last_frame().unwrap();
    assert_eq!(frame.format, PixelFormat::Xrgb8888);
    assert_eq!(frame.pitch, 4);
    assert_eq!(frame.data, 0x00123456_u32.to_ne_bytes());
}

#[test]
fn short_audio_write_propagates_and_ends_the_session() {
    struct Full;
    impl AudioSink for Full {
        fn write_samples(&mut self, _: &[StereoSample]) -> usize {
            0
        }
    }

    let mut session = NativeSession::<OneShot>::load(Content::Bytes(&[1])).unwrap();
    let mut host = Host {
        audio: &mut Full,
        input: &mut retroflux_input::ScriptedInput::default(),
        video: &mut retroflux_video::FrameRecorder::default(),
        av: &mut retroflux_runtime::AvHistory::default(),
    };
    assert!(
        session
            .step(&mut host)
            .unwrap_err()
            .to_string()
            .contains("0 of 1")
    );
    assert!(session.reset().is_err());
}
