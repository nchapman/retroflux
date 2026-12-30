use retroflux_compare::{ByteDifference, Channel::*, Error, compare, compare_with_firmware};
use retroflux_recording::{Frame, Recording, Replay, content_id};
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, CoreOption, Device, Emulator,
    FirmwareRequirement, FrameContext, Geometry, LiveMemory, LoadConfig, LoadContent, MemoryLayout,
    Step,
};

const ALL: &[retroflux_compare::Channel] = &[Video, Audio, Av, System, Vram, Save, Rtc];

fn replay() -> Replay {
    replay_with(None, false)
}

fn replay_with(content: Option<&[u8]>, single_pad: bool) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("route.rfr");
    let mut recording =
        Recording::create_with_controllers(&path, content_id(content).unwrap(), single_pad)
            .unwrap();
    for n in 1..=3 {
        let mut input = Frame::default();
        input.0[30] = n;
        input.0[38..40].copy_from_slice(&(-1000 * i16::from(n)).to_le_bytes());
        recording.push(input).unwrap();
    }
    recording.publish(3, |_| Ok(())).unwrap();
    Replay::open(&path).unwrap()
}

// Distinct emulator types use different pixel formats and audio batching.
struct Machine<const PACKED: bool, const REQUIRED: bool = false> {
    behavior: String,
    ram: [u8; 2],
    fps: f64,
}

type Reference = Machine<false>;
type Candidate = Machine<true>;

impl<const PACKED: bool, const REQUIRED: bool> Emulator for Machine<PACKED, REQUIRED> {
    const FIRMWARE: &'static [FirmwareRequirement] = &[FirmwareRequirement {
        required: REQUIRED,
        ..FirmwareRequirement::required("boot.bin", 1)
    }];

    const INFO: CoreInfo = CoreInfo {
        name: "test",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "behavior",
        "Test behavior",
        "normal",
        &[
            "normal",
            "initial",
            "change",
            "skip",
            "twice",
            "stop",
            "fail",
            "invalid",
            "absent",
            "vanish",
            "shrink",
            "short",
            "small",
            "accept",
            "mutate",
            "unsupported",
            "terminal",
            "rumble",
            "no rumble",
        ],
    )];

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        if let LoadContent::Bytes(bytes) = content {
            assert_eq!(bytes, b"expected");
        }
        let mut machine = Self {
            behavior: config.option("behavior").unwrap().into(),
            ram: [0; 2],
            fps: 60.0,
        };
        match machine.behavior.as_str() {
            "initial" => {
                machine.ram[1] = 7;
                machine.fps = 50.0;
            }
            "invalid" => machine.fps = 0.0,
            _ => {}
        }
        if let Some(bytes) = config.firmware("boot.bin") {
            machine.ram[1] += bytes[0];
        }
        Ok(machine)
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 2,
                aspect_ratio: None,
            },
            frames_per_second: self.fps,
            sample_rate_hz: 48000.0,
        }
    }

    fn system_ram(&self) -> &[u8] {
        match self.behavior.as_str() {
            "absent" => &[],
            "small" => &self.ram[..1],
            "vanish" if self.ram[0] > 0 => &[],
            "shrink" if self.ram[0] > 0 => &self.ram[..1],
            _ => &self.ram,
        }
    }

    fn video_ram(&self) -> &[u8] {
        self.system_ram()
    }

    const ATOMIC_RESTORE: bool = true;
    const STATE_BYTES: usize = 2;

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&self.ram);
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if self.behavior == "unsupported" {
            return Err("unsupported".into());
        }
        if bytes[1] == 0xff && self.behavior != "accept" {
            // Simulate identical, unserialized damage on both adapters.
            if bytes[0] == 0xfe {
                self.behavior = "damage rtc".into();
            }
            match self.behavior.as_str() {
                "mutate" => self.ram[1] = 1,
                "terminal" => self.fps = 30.0,
                _ => {}
            }
            return Err("invalid tag".into());
        }
        self.ram.copy_from_slice(bytes);
        Ok(())
    }

    fn save_ram_bytes(&self) -> usize {
        usize::from(self.behavior != "absent")
    }

    fn rtc_bytes(&self) -> usize {
        self.save_ram_bytes()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        bytes[0] = self.ram[1];
    }

    fn init_rtc(&self, bytes: &mut [u8]) {
        bytes[0] = self.ram[1];
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.ram[0] += 1;
        let n = self.ram[0];
        assert_eq!(frame.joypad(3).0, u16::from(n));
        let axis = Control {
            device: Device::Analog,
            index: 1,
            id: 1,
        };
        assert_eq!(frame.input(3, axis), -1000 * i16::from(n));
        if matches!(self.behavior.as_str(), "rumble" | "no rumble") {
            let strength = if PACKED { 513 } else { 257 };
            let accepted = frame.set_rumble(1, retroflux_sdk::RumbleMotor::Weak, strength);
            assert_eq!(accepted, self.behavior == "rumble");
        }
        if self.behavior == "fail" {
            return Err("synthetic failure".into());
        }
        if self.behavior == "damage rtc" {
            frame.rtc()[0].set(99);
        }
        let change = n == 2 && self.behavior == "change";
        if change {
            self.ram[1] = 9;
            frame.save_ram()[0].set(10);
            frame.rtc()[0].set(11);
            self.fps = 30.0;
            assert!(frame.configure(self.av_info()));
        }
        if !PACKED {
            frame.present_rgb565(&[0xf800, 123, 0], 1, 2, 2)?;
            frame.write_audio_pairs(&[[1, 2], [3, -4]])?;
        } else {
            match self.behavior.as_str() {
                "skip" if n == 2 => {}
                "twice" if n == 2 => {
                    assert!(frame.repeat_frame());
                    assert!(frame.repeat_frame());
                }
                _ if change => frame.present_xrgb8888(&[0xff0000, 0xff], 1, 2, 1)?,
                _ if n > 1 => assert!(frame.repeat_frame()),
                _ => frame.present_xrgb8888(&[0xffff0000, 0], 1, 2, 1)?,
            }
            frame.write_audio_pairs(&[[1, 2]])?;
            if self.behavior != "short" {
                frame.write_audio_pairs(&[[3, if change { -5 } else { -4 }]])?;
            }
        }
        Ok(if self.behavior == "stop" {
            Step::Shutdown
        } else {
            Step::Continue
        })
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
}

struct Live<const STRIDE: u8> {
    system: LiveMemory,
    video: LiveMemory,
}

impl<const STRIDE: u8> Emulator for Live<STRIDE> {
    const INFO: CoreInfo = Reference::INFO;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            system: LiveMemory::new(1),
            video: LiveMemory::new(1),
        })
    }

    fn memory_layout(&self) -> MemoryLayout {
        MemoryLayout {
            system: Some(self.system.clone()),
            video: Some(self.video.clone()),
            ..MemoryLayout::default()
        }
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.0,
            sample_rate_hz: 48000.0,
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.system.cells()[0].set(0);
        self.video.cells()[0].set(0);
        Ok(())
    }

    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let n = self.system.cells()[0].get() + STRIDE;
        self.system.cells()[0].set(n);
        self.video.cells()[0].set(n + 10);
        Ok(Step::Continue)
    }
}

#[test]
fn live_only_ram_diverges_without_output_changes() {
    let result = compare::<Live<1>, Live<2>>(
        replay(),
        Content::None,
        &[Video, Audio, Av, System, Vram],
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(result.frame, 1);
    assert_eq!(result.differences.len(), 2);
    for (diff, (channel, reference, candidate)) in result
        .differences
        .iter()
        .zip([(System, 1, 2), (Vram, 11, 12)])
    {
        assert_eq!(diff.channel, channel);
        assert_eq!(
            diff.byte,
            Some(ByteDifference {
                offset: 0,
                reference,
                candidate
            })
        );
    }
}

fn run(
    a: &str,
    b: &str,
    channels: &[retroflux_compare::Channel],
) -> Result<retroflux_compare::Comparison, Error> {
    compare::<Reference, Candidate>(
        replay(),
        Content::None,
        channels,
        &[("behavior", a)],
        &[("behavior", b)],
    )
}

#[test]
fn rumble_requires_selection_and_reports_the_first_step() {
    assert!(run("no rumble", "no rumble", &[Av]).unwrap().matched());
    let result = run("rumble", "rumble", &[Av, Rumble]).unwrap();
    assert_eq!(result.frame, 1);
    assert_eq!(result.differences.len(), 1);
    let diff = &result.differences[0];
    assert_eq!(diff.channel, Rumble);
    assert_eq!(diff.byte, None);
    assert_eq!(
        diff.rumble,
        Some(retroflux_compare::RumbleDifference {
            port: 1,
            motor: "weak",
            reference: 257,
            candidate: 513,
        })
    );
    assert_eq!(diff.detail, "port 1 (P2) weak: 257 vs 513");
}

#[test]
fn normalization_and_full_input_match_through_replay_end() {
    let result = compare::<Reference, Candidate>(replay(), Content::None, ALL, &[], &[]).unwrap();
    assert!(result.matched());
    assert_eq!(result.frame, 3);
    assert_eq!(result.input.0[30], 3);
    assert!(!result.reference_shutdown);
}

#[test]
fn power_on_compares_initial_mode_and_all_memory_before_input() {
    let result = run("normal", "initial", ALL).unwrap();
    assert_eq!((result.frame, result.input), (0, Frame::default()));
    assert_eq!(result.differences.len(), 5);
    assert_eq!(result.differences[0].channel, Av);
    for diff in &result.differences[1..] {
        assert_eq!(diff.byte.as_ref().unwrap().candidate, 7);
    }
}

#[test]
fn first_divergence_reports_all_channels_in_order() {
    let result = run("normal", "change", ALL).unwrap();
    assert!(!result.matched());
    assert_eq!(result.frame, 2);
    assert_eq!(result.input.0[30], 2);
    let diffs = result.differences;
    assert_eq!(diffs.iter().map(|d| d.channel).collect::<Vec<_>>(), ALL);
    assert_eq!(diffs[0].detail, "pixel (0, 1): #000000 vs #0000ff");
    assert_eq!(diffs[1].detail, "sample 1 right: -4 vs -5");
    assert!(diffs[2].detail.contains("30.0"));
    assert_eq!(
        diffs[3].byte,
        Some(ByteDifference {
            offset: 1,
            reference: 0,
            candidate: 9
        })
    );
    assert_eq!(diffs[5].byte.as_ref().unwrap().candidate, 10);
    assert_eq!(diffs[6].byte.as_ref().unwrap().candidate, 11);
}

#[test]
fn skipped_and_extra_presentations_and_short_audio_are_observable() {
    for (behavior, expected) in [
        ("skip", "0x0 (0 presentations)"),
        ("twice", "1x2 (2 presentations)"),
    ] {
        let result = run("normal", behavior, &[Video]).unwrap();
        assert_eq!(result.frame, 2);
        assert!(result.differences[0].detail.ends_with(expected));
    }
    let result = run("normal", "short", &[Audio]).unwrap();
    assert_eq!(result.differences[0].detail, "2 vs 1 stereo samples");
    assert!(run("normal", "short", &[Video]).unwrap().matched());
}

#[test]
fn shutdown_is_independent_of_channel_selection() {
    let result = run("normal", "stop", &[Av]).unwrap();
    assert!(!result.matched());
    assert_eq!(result.frame, 1);
    assert!(result.candidate_shutdown && !result.reference_shutdown);
    assert!(result.differences.is_empty());
    let result = run("stop", "stop", ALL).unwrap();
    assert!(result.matched());
    assert!(result.reference_shutdown && result.candidate_shutdown);
    assert_eq!(result.frame, 1);
}

#[test]
fn missing_or_unstable_memory_is_an_error_even_when_other_channels_differ() {
    for channel in [System, Vram, Save, Rtc] {
        assert!(
            matches!(run("initial", "absent", &[Av, channel]), Err(Error::Memory { frame: 0, side: "candidate", channel: c, .. }) if c == channel)
        );
        assert!(matches!(
            run("absent", "absent", &[channel]),
            Err(Error::Memory {
                frame: 0,
                side: "reference",
                ..
            })
        ));
    }
    for behavior in ["vanish", "shrink"] {
        assert!(matches!(
            run(behavior, "normal", &[System]),
            Err(Error::Memory {
                frame: 1,
                side: "reference",
                ..
            })
        ));
    }
    assert!(run("normal", "absent", &[Av]).unwrap().matched());
}

#[test]
fn rejects_invalid_selection_content_and_consumed_input() {
    assert!(matches!(
        run("normal", "normal", &[]),
        Err(Error::EmptySelection)
    ));
    assert!(matches!(
        run("normal", "normal", &[Av, Av]),
        Err(Error::Duplicate(Av))
    ));
    let result = compare::<Reference, Candidate>(replay(), Content::Bytes(&[]), ALL, &[], &[]);
    assert!(matches!(result, Err(Error::Recording(_))));
    let mut partial = replay();
    partial.read_frame().unwrap();
    let result = compare::<Reference, Candidate>(
        partial,
        Content::None,
        ALL,
        &[],
        &[("behavior", "initial")],
    );
    assert!(matches!(result, Err(Error::Recording(_))));
    let mut exhausted = replay();
    for _ in 0..exhausted.frames() {
        exhausted.read_frame().unwrap();
    }
    let result = compare::<Reference, Candidate>(exhausted, Content::None, ALL, &[], &[]);
    assert!(matches!(result, Err(Error::Recording(_))));
}

#[test]
fn bad_options_invalid_mode_and_step_errors_identify_side_and_frame() {
    for behavior in ["unknown", "invalid"] {
        assert!(matches!(
            run("normal", behavior, ALL),
            Err(Error::Machine {
                frame: 0,
                side: "candidate",
                ..
            })
        ));
    }
    let error = run("fail", "normal", ALL).unwrap_err();
    assert!(matches!(
        error,
        Error::Machine {
            frame: 1,
            side: "reference",
            ..
        }
    ));
    assert!(error.to_string().contains("synthetic failure"));
}

#[test]
fn native_comparison_rejects_libretro_controller_pins() {
    let pinned = replay_with(None, true);
    let result = compare::<Reference, Candidate>(pinned, Content::None, ALL, &[], &[]);
    assert!(matches!(result, Err(Error::Recording(_))));
}

#[test]
fn content_identity_is_checked_before_loading_either_emulator() {
    let route = || replay_with(Some(b"expected"), false);
    let run =
        |bytes| compare::<Reference, Candidate>(route(), Content::Bytes(bytes), ALL, &[], &[]);
    assert!(run(b"expected").unwrap().matched());
    assert!(matches!(run(b"different"), Err(Error::Recording(_))));
}

#[test]
fn different_stable_memory_lengths_are_a_difference_not_a_failure() {
    let result = run("normal", "small", &[System]).unwrap();
    assert_eq!(result.frame, 0);
    assert_eq!(result.differences[0].byte, None);
    assert_eq!(result.differences[0].detail, "2 vs 1 bytes");
}

#[test]
fn firmware_and_options_are_independent_at_power_on() -> Result<(), Error> {
    let result = compare_with_firmware::<Machine<false, true>, Candidate>(
        replay(),
        Content::None,
        &[System],
        &[("behavior", "initial")],
        &[],
        &[("boot.bin", &[2])],
        &[("boot.bin", &[3])],
    )?;
    assert_eq!(result.frame, 0);
    assert_eq!(
        result.differences[0].byte,
        Some(ByteDifference {
            offset: 1,
            reference: 9,
            candidate: 3,
        })
    );

    let result = compare_with_firmware::<Machine<false, true>, Candidate>(
        replay(),
        Content::None,
        ALL,
        &[],
        &[],
        &[("boot.bin", &[0])],
        &[],
    )?;
    assert!(result.matched());
    assert_eq!(result.frame, 3);
    Ok(())
}

#[test]
fn firmware_errors_identify_the_side_without_echoing_inputs() {
    let missing =
        compare::<Machine<false, true>, Candidate>(replay(), Content::None, ALL, &[], &[])
            .unwrap_err();
    assert_eq!(
        missing.to_string(),
        "reference failed at frame 0: missing required firmware: boot.bin"
    );

    let invalid = compare_with_firmware::<Reference, Candidate>(
        replay(),
        Content::None,
        ALL,
        &[],
        &[],
        &[],
        &[("private/path", b"secret")],
    )
    .unwrap_err();
    assert_eq!(
        invalid.to_string(),
        "candidate failed at frame 0: undeclared firmware filename"
    );
}

mod parity {
    use super::{Candidate, Live, Reference};
    use retroflux_compare::parity::{Error, Frame, Parity, buttons};
    use retroflux_compare::{ByteDifference, Channel};
    use retroflux_sdk::{Button, Content, Load, NativeSession, Step};

    // Stand in for the loader with a second SDK session. As with libretro,
    // negotiate AV on the supplied host before returning the loaded session.
    fn pair(
        behavior: &str,
        boot: u8,
    ) -> Result<Parity<Reference, NativeSession<Candidate>>, Error> {
        let native = NativeSession::load(Content::None).unwrap();
        Parity::start(native, |host| {
            let export = NativeSession::<Candidate>::load(
                Load::content(Content::None)
                    .options(&[("behavior", behavior)])
                    .firmware(&[("boot.bin", &[boot])]),
            )?;
            assert!(host.av.configure(export.av_info()));
            Ok(export)
        })
    }

    #[test]
    fn bounds_reject_invalid_initial_rasters_before_opening_the_export() {
        let geometry = retroflux_sdk::VideoGeometry::bounded(1, 1);
        let native = NativeSession::<Reference>::load(Content::None).unwrap();
        let result = Parity::start_with_geometry(
            native,
            geometry,
            |_| -> Result<NativeSession<Candidate>, retroflux_sdk::CoreError> {
                panic!("the native raster is too tall");
            },
        );
        assert!(matches!(
            result,
            Err(Error::Machine {
                frame: 0,
                side: "native",
                ..
            })
        ));
    }

    #[test]
    fn nominal_width_applies_to_native_metadata_only() {
        let geometry = retroflux_sdk::VideoGeometry::bounded(2, 2).with_base_width(2);
        let start = |width, height| {
            let native = NativeSession::<Reference>::load(Content::None).unwrap();
            Parity::start_with_geometry(native, geometry, |host| {
                let export = NativeSession::<Candidate>::load(Content::None)?;
                let mut mode = export.av_info();
                mode.geometry.width = width;
                mode.geometry.height = height;
                assert!(host.av.configure(mode));
                Ok(export)
            })
        };
        for (width, height) in [(1, 2), (2, 1)] {
            assert!(
                matches!(start(width, height), Err(Error::Divergence {frame: 0, difference}) if difference.channel == Channel::Av)
            );
        }
        let mut pair = start(2, 2).unwrap();
        // The stand-in reports its actual width at the first step instead of
        // keeping the advertised base. Matching pixels must not hide the error.
        assert!(
            matches!(pair.step(input(1)), Err(Error::Divergence {frame: 1, difference}) if difference.channel == Channel::Av)
        );
    }

    #[test]
    fn live_only_parity_reads_current_ram_and_returns_owned_snapshots() -> Result<(), Error> {
        let native = NativeSession::<Live<1>>::load(Content::None).unwrap();
        let mut pair = Parity::start(native, |host| {
            let export = NativeSession::<Live<1>>::load(Content::None)?;
            assert!(host.av.configure(export.av_info()));
            Ok(export)
        })?;
        let export = pair.export.memory_map().unwrap();
        let system = export.layout().system.as_ref().unwrap();
        let video = export.layout().video.as_ref().unwrap();
        pair.step(Frame::default())?;
        let first = pair.memory(Channel::System, |_, _| Ok(system.snapshot()))?;
        pair.step(Frame::default())?;
        assert_eq!(
            pair.memory(Channel::System, |_, _| Ok(system.snapshot()))?,
            [2]
        );
        assert_eq!(
            pair.memory(Channel::Vram, |_, _| Ok(video.snapshot()))?,
            [12]
        );
        assert_eq!(first, [1]);
        Ok(())
    }

    fn input(n: u8) -> Frame {
        let mut input = buttons(&[
            (0, Button::A),
            (3, if n == 1 { Button::B } else { Button::Y }),
        ]);
        input.0[38..40].copy_from_slice(&(-1000 * i16::from(n)).to_le_bytes());
        input
    }

    #[test]
    fn steps_full_input_and_reacquires_memory_after_cross_restore() -> Result<(), Error> {
        let mut pair = pair("normal", 0)?;
        let state = pair.checkpoint()?;
        for n in 1..=2 {
            let output = pair.step(input(n))?;
            assert!(!output.video.is_empty());
            assert_eq!(output.audio.len(), 8);
            let bytes = pair.memory(Channel::System, |s, _| Ok(s.system_ram().to_vec()))?;
            assert_eq!(bytes, [n, 0]);
        }
        pair.restore_battery(&[42])?;
        pair.restore(&state)?;
        assert_eq!(pair.battery()?, [42]);
        let bytes = pair.memory(Channel::Vram, |s, _| Ok(s.video_ram().to_vec()))?;
        assert_eq!(bytes, [0, 0]);
        pair.step(input(1))?;
        assert_eq!(pair.frame(), 3);
        Ok(())
    }

    #[test]
    fn atomic_rejection_replays_the_control_with_both_live_regions() -> Result<(), Error> {
        let mut pair = pair("normal", 0)?;
        pair.restore_battery(&[42])?;
        pair.restore_rtc(&[73])?;
        pair.rejects_corruption(
            |bytes| bytes[1] = 0xff,
            |e| e.to_string() == "invalid tag",
            input(1),
        )?;
        assert_eq!(pair.frame(), 2);
        assert_eq!(pair.checkpoint()?, [1, 0]);
        assert_eq!(pair.battery()?, [42]);
        assert_eq!(pair.rtc()?, [73]);
        pair.step(input(2))?;
        Ok(())
    }

    #[test]
    fn rejection_allows_absent_regions_only_when_both_sides_agree() -> Result<(), Error> {
        let options = [("behavior", "absent")];
        let load = || Load::content(Content::None).options(&options);
        let native = NativeSession::<Reference>::load(load()).unwrap();
        let mut absent = Parity::start(native, |host| {
            let export = NativeSession::<Candidate>::load(load())?;
            assert!(host.av.configure(export.av_info()));
            Ok(export)
        })?;
        absent.rejects_corruption(
            |bytes| bytes[1] = 0xff,
            |e| e.to_string() == "invalid tag",
            input(1),
        )?;
        let mut missing = pair("absent", 0)?;
        let error = missing
            .rejects_corruption(|bytes| bytes[1] = 0xff, |_| true, input(1))
            .unwrap_err();
        assert!(error.to_string().contains("battery size"));
        assert_eq!(missing.frame(), 0);
        Ok(())
    }

    #[test]
    fn rejection_detects_matching_hidden_damage_on_the_next_frame() {
        let error = pair("normal", 0)
            .unwrap()
            .rejects_corruption(
                |bytes| bytes.copy_from_slice(&[0xfe, 0xff]),
                |e| e.to_string() == "invalid tag",
                input(1),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("RTC differs from control"),
            "{error}"
        );
    }

    #[test]
    fn rejection_requires_changed_bytes_a_working_decoder_and_a_usable_session() {
        for (behavior, expected) in [
            ("accept", "accepted corrupt"),
            ("mutate", "first state difference"),
            ("unsupported", "unsupported"),
            ("terminal", "checkpoint"),
        ] {
            let error = pair(behavior, 0)
                .unwrap()
                .rejects_corruption(
                    |bytes| bytes[1] = 0xff,
                    |e| e.to_string() == "invalid tag",
                    input(1),
                )
                .unwrap_err();
            assert!(error.to_string().contains(expected), "{behavior}: {error}");
        }
        let mut unchanged = pair("normal", 0).unwrap();
        assert!(
            unchanged
                .rejects_corruption(|_| {}, |_| true, input(1))
                .is_err()
        );
        assert_eq!(unchanged.frame(), 0);
        let error = pair("normal", 0)
            .unwrap()
            .rejects_corruption(|bytes| bytes[1] = 0xff, |_| false, input(1))
            .unwrap_err();
        assert!(error.to_string().contains("invalid tag"));
    }

    #[test]
    fn rtc_reports_divergence_and_rejects_wrong_length() {
        let error = pair("normal", 9).unwrap().rtc().unwrap_err();
        assert!(
            matches!(error, Error::Divergence { difference, .. } if difference.channel == Channel::Rtc)
        );
        assert!(pair("normal", 0).unwrap().restore_rtc(&[]).is_err());
    }

    #[test]
    fn first_output_difference_identifies_boundary_and_channel() {
        for (behavior, frame, channel, detail) in [
            ("initial", 0, Channel::Av, "50.0"),
            ("short", 1, Channel::Audio, "2 vs 1 stereo samples"),
            ("change", 2, Channel::Video, "pixel (0, 1)"),
        ] {
            let run = || -> Result<(), Error> {
                let mut pair = pair(behavior, 0)?;
                pair.step(input(1))?;
                pair.step(input(2))?;
                Ok(())
            };
            let error = run().unwrap_err();
            assert!(error.to_string().contains(detail));
            assert!(
                matches!(error, Error::Divergence { frame: f, difference } if f == frame && difference.channel == channel)
            );
        }
    }

    #[test]
    fn checkpoint_and_live_battery_locate_the_first_unequal_byte() {
        let mut state = pair("normal", 9).unwrap();
        assert!(matches!(
            state.checkpoint(),
            Err(Error::State {
                frame: 0,
                offset: 1,
                ..
            })
        ));
        let mut battery = pair("normal", 9).unwrap();
        let Error::Divergence { frame, difference } = battery.battery().unwrap_err() else {
            panic!()
        };
        assert_eq!((frame, difference.channel), (0, Channel::Save));
        assert_eq!(
            difference.byte,
            Some(ByteDifference {
                offset: 0,
                reference: 0,
                candidate: 9
            })
        );
    }

    #[test]
    fn missing_memory_shutdown_and_session_failure_are_not_matches() {
        let mut missing = pair("absent", 0).unwrap();
        let error = missing
            .memory(Channel::System, |s, _| Ok(s.system_ram().to_vec()))
            .unwrap_err();
        assert!(matches!(
            error,
            Error::Machine {
                frame: 0,
                side: "export",
                ..
            }
        ));
        let mut stop = pair("stop", 0).unwrap();
        assert!(matches!(
            stop.step(input(1)),
            Err(Error::Shutdown {
                frame: 1,
                native: Step::Continue,
                export: Step::Shutdown,
            })
        ));
        let mut fail = pair("fail", 0).unwrap();
        assert!(matches!(
            fail.step(input(1)),
            Err(Error::Machine {
                frame: 1,
                side: "export",
                operation: "step",
                ..
            })
        ));
    }
}
