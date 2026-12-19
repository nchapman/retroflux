use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, Firmware, FirmwareRequirement,
    FrameContext, Geometry, Step,
};
use retroflux_test_host::TestHost;

struct Tone(i16);

impl Emulator for Tone {
    const INFO: CoreInfo = CoreInfo {
        name: "Tone",
        version: "1",
        extensions: &["tone"],
        supports_no_content: false,
    };
    const OPTIONS: &'static [CoreOption] = &[CoreOption {
        key: "volume",
        description: "Volume",
        default: "1",
        values: &["1", "2"],
    }];
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        FirmwareRequirement {
            name: "tone.bin",
            size: 2,
            required: true,
        },
        FirmwareRequirement {
            name: "offset",
            size: 1,
            required: false,
        },
    ];

    fn load(_: Content<'_>) -> Result<Self, CoreError> {
        panic!("expected firmware hook")
    }
    fn load_with_firmware(
        content: Content<'_>,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        let Content::Bytes([note]) = content else {
            panic!("missing note")
        };
        let [("volume", volume)] = options else {
            panic!("missing volume")
        };
        let [base, 1] = firmware.get("tone.bin").unwrap() else {
            return Err("unsupported revision".into());
        };
        let offset = firmware.get("offset").unwrap_or(&[0])[0];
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
    fn reset(&mut self) {}
}

const NOTE: Content<'_> = Content::Bytes(&[3]);

#[test]
fn configured_load_borrows_firmware_separately_for_each_machine() -> Result<(), CoreError> {
    let mut first = TestHost::<Tone>::load_with_firmware(
        NOTE,
        &[("volume", "2")],
        &[("offset", &[5]), ("tone.bin", &[7, 1])],
    )?;
    let mut second = TestHost::<Tone>::load_with_firmware(NOTE, &[], &[("tone.bin", &[2, 1])])?;
    first.run_frames(1)?;
    second.run_frames(1)?;
    assert_eq!(first.audio.samples()[0].left, 30);
    assert_eq!(second.audio.samples()[0].left, 5);
    assert!(TestHost::<Tone>::load(NOTE).is_err());
    Ok(())
}

#[test]
fn invalid_inputs_fail_before_load_and_the_core_can_check_revision() {
    let check = |files: &[(&str, &[u8])], expected: &str| {
        let error = TestHost::<Tone>::load_with_firmware(NOTE, &[], files)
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
