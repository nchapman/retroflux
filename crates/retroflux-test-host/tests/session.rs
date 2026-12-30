use retroflux_core::{AudioSink, AvSink, Host, PixelFormat};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, Execution, FrameContext, Geometry, LoadConfig,
    LoadContent, NativeSession, Pixels, Step, StereoSample,
};
use retroflux_test_host::{TestHost, VideoCount, VideoFrame, VideoSink};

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

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let LoadContent::Bytes(bytes) = content else {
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
        frame.present(Pixels::Xrgb8888(&[[0x00123456]]))?;
        Ok(Step::Shutdown)
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
}

#[test]
fn borrowed_replay_input_leaves_the_script_queued_and_uses_the_same_sinks() {
    use retroflux_input::ScriptedInput;
    use retroflux_sdk::{Button, host::InputSource};
    use retroflux_test_host::CountingHost;

    let mut host: CountingHost<OneShot> = TestHost::load_counting(Content::Bytes(&[1])).unwrap();
    let button = Button::A.control();
    host.input.push([((0, button), 1)].into());
    let mut replay = ScriptedInput::default();
    replay.push([((0, button), 2)].into());
    let (session, mut services) = host.parts_with_input(&mut replay);
    assert_eq!(session.step(&mut services).unwrap(), Step::Shutdown);
    assert_eq!(replay.state(0, button), 2);
    assert_eq!(host.input.state(0, button), 0);
    host.input.poll();
    assert_eq!(host.input.state(0, button), 1);
    assert_eq!(host.video.presentations(), 1);
    assert_eq!(host.audio.samples(), 1);
}

#[test]
fn required_content_is_checked_before_calling_the_core() {
    assert!(TestHost::<OneShot>::load(Content::None).is_err());
}

#[test]
fn invalid_initial_mode_is_rejected_at_load() {
    assert!(NativeSession::<OneShot>::load(Content::Bytes(&[])).is_err());
}

#[test]
fn rejected_configuration_ends_the_session_before_output() {
    struct Reject;
    impl retroflux_core::AvSink for Reject {
        fn configure(&mut self, mode: AvInfo) -> bool {
            assert!(mode.is_valid());
            false
        }
    }
    let session = NativeSession::<OneShot>::load(Content::Bytes(&[1])).unwrap();
    let mut host = TestHost::from_session(
        session,
        VideoCount::default(),
        retroflux_audio::AudioRecorder::default(),
        Reject,
    );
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

    let mut host =
        TestHost::<OneShot>::load_streaming(Content::Bytes(&[1]), VideoCount::default(), Full)
            .unwrap();
    assert!(
        host.run_frames(1)
            .unwrap_err()
            .to_string()
            .contains("0 of 1")
    );
    assert!(host.reset().is_err());
    assert_eq!(host.video.presentations(), 0);
}

struct Switching {
    mode: AvInfo,
    action: u8,
}

impl Emulator for Switching {
    const INFO: CoreInfo = OneShot::INFO;

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let LoadContent::Bytes([action]) = content else {
            return Err("expected one action".into());
        };
        Ok(Self {
            mode: OneShot { width: 1 }.av_info(),
            action: *action,
        })
    }

    fn av_info(&self) -> AvInfo {
        self.mode
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let mut next = self.mode;
        next.geometry.width = 2;
        next.geometry.height = 2;
        next.frames_per_second = 50.;
        match self.action {
            0 => {
                assert!(!frame.repeat_frame());
                assert!(frame.present_rgb565(&[], 1, 1, 1).is_err());
                frame.present(Pixels::Rgb565(&[[0]]))?;
                assert!(frame.configure(next));
                assert!(!frame.repeat_frame());
                self.mode = next;
                let pixels = Vec::from([1, 2, 0xffff, 3, 4, 0]);
                frame.present_rgb565(&pixels, 2, 2, 3)?;
                assert!(frame.repeat_frame());
                self.action = 1;
            }
            1 => {
                frame.present_xrgb1555(&[1, 2, 3, 4], 2, 2, 2)?;
                self.action = 2;
            }
            2 => frame.present_xrgb8888(&[1, 2, 0, 3, 4], 2, 2, 3)?,
            3 => self.mode = next,
            4 => assert!(frame.configure(next)),
            5 => {
                assert!(frame.present_rgb565(&[], 0, 1, 1).is_err());
                assert!(frame.present_rgb565(&[], 1, 0, 1).is_err());
                assert!(frame.present_xrgb1555(&[0; 4], 2, 2, 1).is_err());
                assert!(frame.present_xrgb8888(&[0; 4], 2, 2, 3).is_err());
                assert!(frame.present_xrgb8888(&[0], 1, 1, usize::MAX).is_err());
                assert!(frame.present_rgb565(&[], 1, 4, usize::MAX / 2).is_err());
            }
            7 => {
                next.geometry.width = 3 - self.mode.geometry.width;
                assert!(frame.configure(next));
                self.mode = next;
                frame.present_rgb565(&[123; 4], next.geometry.width, 2, 2)?;
                assert!(frame.repeat_frame());
                let sample = StereoSample { left: 1, right: -1 };
                frame.write_audio(&[sample; 2])?;
                frame.write_audio(&[sample])?;
            }
            8 => {
                assert!(frame.present(Pixels::Rgb565(&[[1, 2]])).is_err());
            }
            9 => {
                assert!(frame.present_rgb565(&[1, 2], 1, 2, 1).is_err());
            }
            _ => {
                assert!(!frame.configure(AvInfo {
                    sample_rate_hz: f64::NAN,
                    ..next
                }));
                assert!(!frame.configure(AvInfo {
                    frames_per_second: 0.,
                    ..next
                }));
                assert!(!frame.configure(next));
                assert!(frame.message("mode unavailable", 10));
                assert!(!frame.repeat_frame());
            }
        }
        Ok(Step::Continue)
    }
}

#[test]
fn negotiated_modes_persist_across_reset_and_pitched_pixels_preserve_row_gaps() {
    let mut host = TestHost::<Switching>::load(Content::Bytes(&[0])).unwrap();
    host.run_frames(1).unwrap();
    let mode = host.session().av_info();
    assert_eq!(mode.frames_per_second, 50.);
    assert_eq!(host.av.changes(), &[OneShot { width: 1 }.av_info(), mode]);
    assert_eq!(host.video.presentations(), 3);
    let frame = host.video.last_frame().unwrap();
    assert_eq!(frame.format, PixelFormat::Rgb565);
    assert_eq!((frame.width, frame.height, frame.pitch), (2, 2, 6));
    assert_eq!(
        frame.data,
        [1u16, 2, 0xffff, 3, 4].map(u16::to_ne_bytes).as_flattened()
    );
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(host.av.changes()[2], mode);
    assert_eq!(
        host.video.last_frame().unwrap().format,
        PixelFormat::Xrgb1555
    );
    host.run_frames(1).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!(frame.format, PixelFormat::Xrgb8888);
    assert_eq!(frame.pitch, 12);
    assert_eq!(frame.data.len(), 20);
}

#[test]
fn ignored_raster_mismatches_are_terminal_before_delivery() {
    for action in [8, 9] {
        let mut host = TestHost::<Switching>::load(Content::Bytes(&[action])).unwrap();
        assert!(host.run_frames(1).is_err());
        assert_eq!(host.video.presentations(), 0);
        assert!(host.reset().is_err());
    }
}

#[test]
fn unannounced_or_unapplied_mode_changes_are_terminal() {
    for action in [3, 4] {
        let mut host = TestHost::<Switching>::load(Content::Bytes(&[action])).unwrap();
        assert!(host.run_frames(1).is_err());
        assert!(host.reset().is_err());
    }
}

#[test]
fn invalid_slices_never_reach_the_sink() {
    let mut host = TestHost::<Switching>::load(Content::Bytes(&[5])).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(host.video.presentations(), 0);
}

#[test]
fn rejected_changes_preserve_the_mode_and_optional_services_follow_sink_support() {
    struct RejectChanges(Vec<AvInfo>);
    impl retroflux_core::AvSink for RejectChanges {
        fn configure(&mut self, info: AvInfo) -> bool {
            self.0.push(info);
            self.0.len() == 1
        }
        fn message(&mut self, text: &str, frames: u32) -> bool {
            assert_eq!((text, frames), ("mode unavailable", 10));
            true
        }
    }
    struct NoRepeat;
    impl retroflux_core::VideoSink for NoRepeat {
        fn submit_frame(&mut self, _: retroflux_core::VideoFrame<'_>) {
            unreachable!()
        }
        fn repeat_frame(&mut self) -> bool {
            panic!("repeat not advertised")
        }
    }
    let mut session = NativeSession::<Switching>::load(Content::Bytes(&[6])).unwrap();
    let initial = session.av_info();
    let mut av = RejectChanges(vec![]);
    let mut host = Host {
        av: &mut av,
        audio: &mut retroflux_audio::AudioRecorder::default(),
        video: &mut NoRepeat,
        input: &mut retroflux_input::ScriptedInput::default(),
    };
    session.step(&mut host).unwrap();
    assert_eq!(session.av_info(), initial);
    assert_eq!(av.0.len(), 2);
    assert_eq!(av.0[1].frames_per_second, 50.);
}

#[test]
fn counting_keeps_totals_and_only_the_latest_mode_across_budgets() -> Result<(), CoreError> {
    let mut host = TestHost::<Switching>::load_counting(Content::Bytes(&[7]))?;
    host.run_frames(0)?;
    assert_eq!(host.av.current(), None);
    assert!(!host.video.repeat_frame());
    host.run_frames(100_000)?;
    assert_eq!(host.video.presentations(), 200_000);
    assert_eq!(host.audio.samples(), 300_000);
    assert_eq!(host.av.current().unwrap().geometry.width, 1);
    host.reset()?;
    host.run_frames(1)?;
    assert_eq!(host.video.presentations(), 200_002);
    assert_eq!(host.audio.samples(), 300_003);
    assert_eq!(host.av.current().unwrap().geometry.width, 2);
    Ok(())
}

#[test]
fn custom_sinks_observe_borrowed_output_in_order_through_shutdown() -> Result<(), CoreError> {
    use std::cell::Cell;

    struct Video<'a>(&'a Cell<u32>);
    impl VideoSink for Video<'_> {
        fn submit_frame(&mut self, frame: VideoFrame<'_>) {
            assert_eq!(self.0.get(), 1);
            assert_eq!(frame.format, PixelFormat::Xrgb8888);
            self.0
                .set(u32::from_ne_bytes(frame.data.try_into().unwrap()));
        }
    }
    struct Audio<'a>(&'a Cell<u32>);
    impl AudioSink for Audio<'_> {
        fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
            assert_eq!(samples, &[StereoSample { left: 0, right: 1 }]);
            self.0.set(samples[0].right as u32);
            samples.len()
        }
    }

    let value = Cell::new(0);
    let mut host =
        TestHost::<OneShot>::load_streaming(Content::Bytes(&[1]), Video(&value), Audio(&value))?;
    assert_eq!(host.run_frames(10)?, Step::Shutdown);
    assert_eq!(value.get(), 0x00123456);
    assert!(host.run_frames(1).is_err());
    Ok(())
}

#[test]
fn attached_hosts_keep_session_state_and_use_the_standard_sink_policies() -> Result<(), CoreError> {
    let load = || NativeSession::<OneShot>::load(Content::Bytes(&[1]));
    let mut recording = TestHost::recording(load()?);
    let mut counting = TestHost::counting(load()?);
    let mut streaming = TestHost::streaming(
        load()?,
        VideoCount::default(),
        retroflux_test_host::AudioCount::default(),
    );
    assert!(recording.av.supports_rumble());
    let initial = recording.session().av_info();
    let (session, mut host) = recording.parts();
    assert_eq!(
        session.step_in(&mut host, Execution::default())?,
        Step::Shutdown
    );
    assert!(recording.session().is_shutdown());
    assert_eq!(recording.av.changes(), &[initial]);
    assert_eq!(recording.video.presentations(), 1);
    assert_eq!(recording.audio.samples().len(), 1);
    for host in [&mut counting, &mut streaming] {
        assert!(!host.av.supports_rumble());
        assert_eq!(host.run_frames(1)?, Step::Shutdown);
        assert_eq!(host.av.current(), Some(initial));
        assert_eq!(host.video.presentations(), 1);
        assert_eq!(host.audio.samples(), 1);
        assert!(host.session_mut().reset().is_err());
    }
    Ok(())
}
