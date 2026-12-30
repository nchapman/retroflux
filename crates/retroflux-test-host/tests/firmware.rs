use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, FirmwareRequirement, FrameContext,
    Geometry, Load, LoadConfig, LoadContent, Step,
};
use retroflux_test_host::{TestHost, VideoCount};

struct Tone(i16);

impl Emulator for Tone {
    const INFO: CoreInfo = CoreInfo {
        name: "Tone",
        version: "1",
        extensions: &["tone"],
        supports_no_content: false,
    };
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new("volume", "Volume", "1", &["1", "2"])];
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        FirmwareRequirement::required("tone.bin", 2),
        FirmwareRequirement::optional("offset", 1),
    ];

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let LoadContent::Bytes([note]) = content else {
            panic!("missing note")
        };
        let volume = config.option("volume").expect("missing volume");
        let [base, 1] = config.firmware("tone.bin").unwrap() else {
            return Err("unsupported revision".into());
        };
        let offset = config.firmware("offset").unwrap_or(&[0])[0];
        Ok(Self(
            i16::from(*note + *base + offset) * volume.parse::<i16>()?,
        ))
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.write_audio_pairs(&[[self.0, self.0]])?;
        Ok(Step::Continue)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
}

const NOTE: Content<'_> = Content::Bytes(&[3]);

#[test]
fn configured_load_borrows_firmware_separately_for_each_machine() -> Result<(), CoreError> {
    let load = Load::content(NOTE);
    let mut first = TestHost::<Tone>::load(
        load.options(&[("volume", "2")])
            .firmware(&[("offset", &[5]), ("tone.bin", &[7, 1])]),
    )?;
    let mut second = TestHost::<Tone>::load_streaming(
        load.firmware(&[("tone.bin", &[2, 1])]),
        VideoCount::default(),
        retroflux_audio::AudioRecorder::default(),
    )?;
    first.run_frames(1)?;
    second.run_frames(1)?;
    assert_eq!(first.audio.samples()[0].left, 30);
    assert_eq!(second.audio.samples()[0].left, 5);
    assert!(TestHost::<Tone>::load(NOTE).is_err());
    Ok(())
}

#[test]
fn missing_content_reports_the_boot_requirements_before_missing_firmware() {
    let error = TestHost::<Tone>::load(Content::None)
        .err()
        .unwrap()
        .to_string();
    for hint in ["Tone", ".tone", "tone.bin", "2 bytes"] {
        assert!(error.contains(hint), "{error}");
    }
    assert!(!error.contains("offset"));
}

#[test]
fn invalid_inputs_fail_before_load_and_the_core_can_check_revision() {
    let check = |files: &[(&str, &[u8])], expected: &str| {
        let error = TestHost::<Tone>::load(Load::content(NOTE).firmware(files))
            .err()
            .expect("invalid input");
        assert!(error.to_string().contains(expected), "{error}");
    };
    let valid: (&str, &[u8]) = ("tone.bin", &[7, 1]);
    check(&[], "missing required firmware: tone.bin");
    check(&[("TONE.BIN", &[7, 1])], "undeclared");
    check(&[valid, valid], "duplicate");
    check(&[("tone.bin", &[7])], "expected 2 bytes, got 1");
    check(&[valid, ("offset", &[0, 1])], "expected 1 bytes, got 2");
    check(&[("tone.bin", &[7, 2])], "unsupported revision");
}

#[test]
fn benchmark_digest_reflects_options_and_required_firmware() -> Result<(), CoreError> {
    use retroflux_recording::Frame;
    use retroflux_test_host::bench::{Inputs, replay_digest, run};

    let route = [Frame::default()];
    let load = Load::content(NOTE).firmware(&[("tone.bin", &[2, 1])]);
    let louder = load.options(&[("volume", "2")]);
    let report = run::<Tone>("tone", louder, Inputs::Replay(&route))?;
    let digest = |load| replay_digest::<Tone>("tone", load, &route);
    assert_eq!(report.digest, digest(louder)?);
    assert_ne!(report.digest, digest(load)?);
    assert_ne!(
        report.digest,
        digest(louder.firmware(&[("tone.bin", &[3, 1])]))?
    );
    Ok(())
}
