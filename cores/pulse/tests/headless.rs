use retroflux_pulse::{Pulse, REVERSE};
use retroflux_sdk::{Content, Step, StereoSample};
use retroflux_test_host::TestHost;

#[test]
fn one_second_of_output_matches_the_advertised_timing() {
    let mut host = TestHost::<Pulse>::load(Content::None).unwrap();
    host.run_frames(0).unwrap();
    assert!(host.av.changes().is_empty());
    assert_eq!(host.run_frames(60).unwrap(), Step::Continue);

    let [info] = host.av.changes() else {
        panic!("expected a single configuration")
    };
    assert_eq!(info.frames_per_second, 60.0);
    assert_eq!(info.sample_rate_hz, 48_000.0);
    assert_eq!(host.video.presentations(), 60);
    let frame = host.video.last_frame().unwrap();
    assert_eq!((frame.width, frame.height, frame.pitch), (16, 8, 32));
    assert_eq!(frame.width, info.geometry.width);
    assert_eq!(frame.height, info.geometry.height);

    let samples = host.audio.samples();
    assert_eq!(samples.len(), 48_000);
    let (cycles, remainder) = samples.as_chunks::<100>();
    assert!(remainder.is_empty());
    for cycle in cycles {
        assert_eq!(
            cycle[..50],
            [StereoSample {
                left: 2048,
                right: -2048
            }; 50]
        );
        assert_eq!(
            cycle[50..],
            [StereoSample {
                left: -2048,
                right: 2048
            }; 50]
        );
    }
}

fn assert_bar(host: &TestHost<Pulse>, column: usize, color: u16) {
    let frame = host.video.last_frame().unwrap();
    let mut expected = [[0; 2]; 16];
    expected[column] = color.to_ne_bytes();
    assert_eq!(frame.data, [expected; 8].as_flattened().as_flattened());
}

#[test]
fn one_poll_per_frame_drives_video_direction_and_audio() {
    let mut host = TestHost::<Pulse>::load(Content::None).unwrap();
    host.input.push([((0, REVERSE), 1)].into());
    host.run_frames(1).unwrap();
    assert_bar(&host, 0, 0xf800);
    assert_eq!(host.audio.samples()[0].left, -2048);

    host.run_frames(1).unwrap();
    assert_bar(&host, 15, 0x07e0);
    assert_eq!(host.audio.samples()[800].left, 2048);
    host.run_frames(1).unwrap();
    assert_bar(&host, 0, 0x07e0);
}

#[test]
fn configured_recording_and_counting_start_with_the_same_stride() {
    use retroflux_sdk::NativeSession;
    use retroflux_test_host::{AudioCount, LatestAv, VideoCount};

    let options = &[("pulse_stride", "2")];
    let mut recording = TestHost::<Pulse>::load_with_options(Content::None, options).unwrap();
    let session = NativeSession::<Pulse>::load_with_options(Content::None, options).unwrap();
    let mut counting = TestHost::from_session(
        session,
        VideoCount::default(),
        AudioCount::default(),
        LatestAv::default(),
    );
    recording.run_frames(2).unwrap();
    counting.run_frames(2).unwrap();
    assert_bar(&recording, 2, 0x07e0);
    assert_eq!(counting.capture_state().unwrap(), [4]);
    assert_eq!(
        counting.audio.samples(),
        recording.audio.samples().len() as u64
    );
    assert_eq!(counting.video.presentations(), 2);
}

#[test]
fn reset_restores_loaded_state_without_erasing_capture_history() {
    let mut host = TestHost::<Pulse>::load(Content::Bytes(&[7])).unwrap();
    host.run_frames(2).unwrap();
    assert_bar(&host, 8, 0x07e0);
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    assert_bar(&host, 7, 0x07e0);
    assert_eq!(host.video.presentations(), 3);
    assert_eq!(host.av.changes().len(), 2);
}

#[test]
fn rejects_empty_oversized_and_out_of_range_content() {
    for bytes in [&[][..], &[0, 1], &[16]] {
        assert!(TestHost::<Pulse>::load(Content::Bytes(bytes)).is_err());
    }
}
