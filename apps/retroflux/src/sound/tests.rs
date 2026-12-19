use super::*;

#[test]
fn a_blocked_audio_open_cannot_hold_up_launch() {
    let (block, wait) = mpsc::channel::<()>();
    let (claim, requested) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let _ = wait.recv();
        let _ = requested.recv();
    });
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let mut job = Some(Warmup { claim, worker });
        let result = Warmup::claim(&mut job).receive();
        done.send(result.is_none()).unwrap();
    });
    let muted = completed.recv_timeout(Duration::from_secs(1));
    drop(block);
    assert_eq!(muted, Ok(true));
}

#[test]
fn muted_config_skips_even_an_invalid_device() {
    let config = AudioConfig {
        mute: true,
        device: Some("invalid".into()),
        ..AudioConfig::default()
    };
    assert!(open(&config, MODE).unwrap().is_none());
}

const MODE: AvInfo = AvInfo {
    geometry: retroflux_core::Geometry {
        width: 1,
        height: 1,
        aspect_ratio: None,
    },
    frames_per_second: 60.0,
    sample_rate_hz: 48000.0,
};

#[test]
fn device_loss_disables_output_without_repeating_or_skipping_the_step() {
    use retroflux_core::StereoSample;
    use retroflux_input::ScriptedInput;
    use retroflux_runtime::PlaybackClock;
    use retroflux_video::FrameRecorder;

    struct Tone;
    impl Session for Tone {
        type Error = ();

        fn step(&mut self, host: &mut Host<'_>) -> Result<Step, ()> {
            let samples = [StereoSample { left: 1, right: 1 }];
            assert_eq!(host.audio.write_samples(&samples), 1);
            Ok(Step::Continue)
        }
    }

    let (output, callback) = Output::simulated(MODE.sample_rate_hz, 48000, 32).unwrap();
    let mut sound = Some(Sound::new(output, MODE));
    drop(callback);
    let mut recorded = retroflux_audio::AudioRecorder::default();
    for n in 1..=2 {
        let result = Sound::step(
            &mut sound,
            &mut Tone,
            Host {
                video: &mut FrameRecorder::default(),
                audio: &mut recorded,
                input: &mut ScriptedInput::default(),
                av: &mut PlaybackClock::default(),
            },
            MODE,
            false,
        );
        assert_eq!(result, Ok(Step::Continue));
        assert!(sound.is_none());
        assert_eq!(recorded.samples().len(), n);
    }
}
