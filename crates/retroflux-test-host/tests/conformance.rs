use std::cell::Cell;

use retroflux_recording::FRAME_BYTES;
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, ExecutionPhase, FirmwareRequirement,
    FrameContext, Geometry, LiveMemory, Load, LoadConfig, LoadContent, MemoryLayout,
    ObservedEmulator, StateContext, StatePortability, StateSupport, Step,
};
use retroflux_test_host::conformance::{Channel, Checks, Frame, Reset, rejects_corruption};

const MODE: AvInfo = AvInfo {
    geometry: Geometry {
        width: 1,
        height: 1,
        aspect_ratio: None,
    },
    frames_per_second: 60.,
    sample_rate_hz: 48_000.,
};

// Choose faults through content so every load in a check runs the same implementation.
type Counter = TestCounter<false>;
struct TestCounter<const REQUIRED: bool, const DETERMINISTIC: bool = true> {
    fault: Vec<u8>,
    ticks: u8,
    live: Option<LiveMemory>,
    reads: Cell<bool>,
    pending: bool,
}

impl<const REQUIRED: bool, const DETERMINISTIC: bool> Emulator
    for TestCounter<REQUIRED, DETERMINISTIC>
{
    const VIDEO: retroflux_sdk::Video = retroflux_sdk::Renderers::<()>::new()
        .or_pixels(retroflux_sdk::PixelFormat::Rgb565)
        .video();
    const STATE_SUPPORT: StateSupport = if DETERMINISTIC {
        StateSupport::Deterministic
    } else {
        StateSupport::Basic
    };
    const STATE_PORTABILITY: StatePortability = if DETERMINISTIC {
        StatePortability::Portable
    } else {
        StatePortability::SameSession
    };
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        FirmwareRequirement {
            required: REQUIRED,
            ..FirmwareRequirement::required("boot.bin", 1)
        },
        FirmwareRequirement::optional("extra.bin", 1),
    ];

    const INFO: CoreInfo = CoreInfo {
        name: "Counter",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const SAVE_RAM_BYTES: usize = 1;
    const RTC_BYTES: usize = 1;

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        if REQUIRED {
            assert_eq!(config.firmware("boot.bin"), Some(&[1][..]));
            if let Some(extra) = config.firmware("extra.bin") {
                assert_eq!(extra, &[2]);
            }
        }
        let fault = match content {
            LoadContent::Bytes(bytes) => bytes.to_vec(),
            LoadContent::Path(_) => unreachable!(),
            LoadContent::None => vec![],
        };
        thread_local! { static ALTERNATE: Cell<bool> = const { Cell::new(false) }; }
        let ticks = if fault == b"nondeterministic" {
            ALTERNATE.with(|flag| u8::from(flag.replace(!flag.get())))
        } else {
            0
        };
        Ok(Self {
            live: (fault == b"partial live").then(|| LiveMemory::new(1)),
            fault,
            ticks,
            reads: Cell::new(false),
            pending: false,
        })
    }

    fn av_info(&self) -> AvInfo {
        if self.fault == b"dynamic AV" && self.pending {
            AvInfo {
                frames_per_second: 50.,
                ..MODE
            }
        } else {
            MODE
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        if self.fault != b"no reset" {
            self.ticks = 0;
        }
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if self.fault == b"dynamic AV" && frame.joypad(0).0 == 0 {
            self.pending = true;
            assert!(frame.configure(self.av_info()));
        }
        self.ticks += 1;
        let replay = frame.execution().phase == ExecutionPhase::Replay;
        if self.fault == b"input" {
            self.ticks += frame.joypad(0).0.to_le_bytes()[0];
        }
        if self.fault == b"stop prediction" && frame.joypad(0).0 == 0 {
            return Ok(Step::Shutdown);
        }
        let save = &frame.save_ram()[0];
        let rtc = &frame.rtc()[0];
        if self.fault != b"static storage" {
            save.set(save.get() + 2);
            rtc.set(rtc.get() + 3);
        }
        let audio = (save.get() + rtc.get()).into();
        if self.pending && self.ticks == 3 {
            match self.fault.as_slice() {
                b"late save" => save.set(0),
                b"late rtc" => rtc.set(0),
                b"late audio" => frame.write_audio_pairs(&[[1, 1]])?,
                _ => (),
            }
        }
        frame.write_audio_pairs(&[[self.ticks.into(), audio]])?;
        if self.fault == b"wrong format" {
            frame.present_xrgb8888(&[0], 1, 1, 1)?;
        } else {
            frame.present_rgb565(&[self.ticks.into()], 1, 1, 1)?;
        }
        if self.fault == b"stop" {
            return Ok(Step::Shutdown);
        }
        if replay {
            match self.fault.as_slice() {
                b"replay state" => self.ticks += 1,
                b"replay audio" => frame.write_audio_pairs(&[[1, 1]])?,
                b"replay save" => frame.save_ram()[0].set(0),
                b"replay rtc" => frame.rtc()[0].set(0),
                b"replay too far" if self.ticks == 3 => return Err("past replay window".into()),
                _ => (),
            }
        }
        Ok(Step::Continue)
    }

    fn memory_layout(&self) -> MemoryLayout {
        MemoryLayout {
            system: self.live.clone(),
            ..MemoryLayout::default()
        }
    }

    fn system_ram(&self) -> &[u8] {
        if self.fault == b"partial view" && self.pending {
            return &[99];
        }
        if self.fault == b"growing" && self.ticks > 0 {
            return &[0, 1];
        }
        if self.fault == b"unstable" && self.reads.replace(!self.reads.get()) {
            return &[99];
        }
        std::slice::from_ref(&self.ticks)
    }

    fn state_bytes(&self) -> usize {
        if self.fault == b"no states" { 0 } else { 2 }
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&[42, self.ticks]);
        Ok(())
    }

    fn unserialize_for(&mut self, context: StateContext, bytes: &[u8]) -> Result<(), CoreError> {
        assert_ne!(self.fault, b"dynamic AV", "incompatible decoder invoked");
        let result = self.unserialize(bytes);
        if result.is_err() && context == StateContext::Normal && self.fault == b"broken normal hook"
        {
            self.ticks = 99;
        }
        result
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes[0] != 42 && self.fault != b"accept invalid" {
            if let Some(live) = &self.live {
                live.cells()[0].set(99);
            }
            if self.fault == b"partial load" {
                self.ticks = 99;
            }
            self.pending = self.fault.starts_with(b"late ") || self.fault == b"partial view";
            return Err("invalid header".into());
        }
        if self.fault == b"reject all" {
            return Err("valid restore failed".into());
        }
        if self.ticks > bytes[1] && self.fault == b"late rtc" {
            self.pending = true;
        }
        if self.fault != b"ignore state" {
            self.ticks = bytes[1];
        }
        Ok(())
    }
}

impl<const REQUIRED: bool> ObservedEmulator<Vec<u16>> for TestCounter<REQUIRED> {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        observer: &mut Vec<u16>,
    ) -> Result<Step, CoreError> {
        observer.push(frame.joypad(3).0);
        let step = self.run_frame(frame)?;
        if self.ticks == 2 {
            match self.fault.as_slice() {
                b"extra sample" => frame.write_audio_pairs(&[[0, 0]])?,
                b"early stop" => return Ok(Step::Shutdown),
                b"observer error" => return Err("sink full".into()),
                b"hidden change" => self.ticks += 1,
                b"rtc change" => frame.rtc()[0].set(99),
                _ => (),
            }
        }
        Ok(step)
    }
}

fn checks(fault: &[u8]) -> Checks<'_, Counter> {
    static ROUTE: [Frame; 3] = [
        Frame([1; FRAME_BYTES]),
        Frame([2; FRAME_BYTES]),
        Frame([3; FRAME_BYTES]),
    ];
    Checks::new(Content::Bytes(fault), &ROUTE)
}

fn fails(result: Result<(), CoreError>, expected: &str) {
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains(expected),
        "expected {expected:?} in {message:?}"
    );
}

#[test]
fn independent_checks_drive_full_input_and_restore_both_host_regions() -> Result<(), CoreError> {
    let tests = checks(b"")
        .memory(&[Channel::System, Channel::Save, Channel::Rtc])
        .with_state();
    tests.cold()?;
    tests.restore(2)?;
    tests.reset(1, Reset::KeepPersistence)?;
    let mut observer = vec![];
    tests.observed(&mut observer)?;
    assert_eq!(observer, [0x0101, 0x0202, 0x0303]);
    Ok(())
}

#[test]
fn cold_checks_the_initial_boundary_and_requires_complete_playback() {
    fails(
        checks(b"nondeterministic")
            .memory(&[Channel::System])
            .cold(),
        "cold frame 0: System: offset",
    );
    fails(
        checks(b"stop").cold(),
        "cold frame 1: shutdown before route end",
    );
    fails(
        Checks::<Counter>::new(Content::None, &[]).cold(),
        "at least one input",
    );
    fails(checks(b"").restore(3), "at least one input");
    fails(
        Checks::<Counter>::new(
            Load::content(Content::Bytes(b"")).options(&[("unknown", "1")]),
            &[Frame::default()],
        )
        .cold(),
        "cold frame 0 reference",
    );
}

#[test]
fn reset_is_relative_to_the_declared_contract() -> Result<(), CoreError> {
    let no_reset = checks(b"no reset").memory(&[Channel::System]);
    no_reset.reset(1, Reset::Unchanged)?;
    fails(
        no_reset.reset(1, Reset::KeepPersistence),
        "reset frame 1 during Reset(KeepPersistence): System",
    );
    checks(b"").reset(0, Reset::KeepPersistence)?;
    Ok(())
}

#[test]
fn replay_compares_the_resumed_suffix_not_just_restore_success() {
    fails(
        checks(b"ignore state").restore(1),
        "restore frame 2: Video: pixel (0, 0)",
    );
    fails(
        checks(b"no states").restore(1),
        "save states are unsupported",
    );
}

#[test]
fn selected_views_must_exist_and_stay_stable_even_when_both_sides_are_broken() {
    fails(
        checks(b"").memory(&[Channel::Vram]).cold(),
        "cold frame 0: Vram unavailable",
    );
    fails(
        checks(b"growing").memory(&[Channel::System]).cold(),
        "changed length (1 at load, 2 now)",
    );
    fails(
        checks(b"unstable").memory(&[Channel::System]).cold(),
        "cold frame 0: System: offset",
    );
    fails(
        checks(b"").memory(&[Channel::Audio]).cold(),
        "invalid or duplicate",
    );
}

#[test]
fn observation_fails_at_the_first_changed_step_even_for_transient_output() {
    for (fault, expected) in [
        ("extra sample", "Audio: 1 vs 2 stereo samples"),
        ("early stop", "shutdown differs"),
        ("observer error", "sink full"),
        ("hidden change", "serialized state differs"),
        ("rtc change", "Rtc: offset"),
    ] {
        let mut observer = vec![];
        let result = checks(fault.as_bytes())
            .with_state()
            .observed(&mut observer);
        fails(result, expected);
        assert_eq!(observer.len(), 2);
    }
}

#[test]
fn rejection_checks_for_partial_mutation_and_rejects_vacuous_tests() -> Result<(), CoreError> {
    let invalidate = |bytes: &mut [u8]| bytes[0] = 0;
    rejects_corruption(Load::content(Content::None).build::<Counter>()?, invalidate)?;
    for (fault, message) in [
        ("accept invalid", "accepted corrupt state"),
        ("partial load", "mutated machine"),
        ("no states", "unavailable"),
    ] {
        fails(
            rejects_corruption(
                Load::content(Content::Bytes(fault.as_bytes())).build::<Counter>()?,
                invalidate,
            ),
            message,
        );
    }
    fails(
        rejects_corruption(Load::content(Content::None).build::<Counter>()?, |_| {}),
        "did not change",
    );
    Ok(())
}

#[test]
fn rejection_at_a_checkpoint_compares_the_entire_continuation() -> Result<(), CoreError> {
    let invalidate = |bytes: &mut [u8]| {
        assert_eq!(bytes, [42, 1]);
        bytes[0] = 0;
    };
    checks(b"")
        .memory(&[Channel::System, Channel::Save, Channel::Rtc])
        .rejects_corruption(1, invalidate)?;
    for (fault, message) in [
        ("accept invalid", "accepted corrupt state"),
        ("reject all", "valid restore failed"),
        ("partial load", "mutated machine"),
        ("late save", "frame 3: Save: offset"),
        ("late rtc", "frame 3: Rtc: offset"),
        ("late audio", "frame 3: Audio:"),
        ("no states", "unsupported"),
    ] {
        fails(
            checks(fault.as_bytes()).rejects_corruption(1, invalidate),
            message,
        );
    }
    fails(
        checks(b"partial view")
            .memory(&[Channel::System])
            .rejects_corruption(1, invalidate),
        "System: offset",
    );
    // The legacy system slice is unchanged; the live allocation takes precedence.
    fails(
        checks(b"partial live")
            .memory(&[Channel::System])
            .rejects_corruption(1, invalidate),
        "System: offset",
    );
    fails(checks(b"").rejects_corruption(0, |_| {}), "did not change");
    fails(
        checks(b"").rejects_corruption(3, invalidate),
        "at least one input",
    );
    Ok(())
}

#[test]
fn rewind_keeps_newer_host_storage_and_replays_from_the_old_boundary() -> Result<(), CoreError> {
    checks(b"")
        .memory(&[Channel::Save, Channel::Rtc])
        .with_state()
        .restore_with_newer_persistence(1, 3)?;
    fails(
        checks(b"ignore state")
            .with_state()
            .restore_with_newer_persistence(0, 2),
        "serialized state differs",
    );
    fails(
        checks(b"late rtc").restore_with_newer_persistence(1, 2),
        "frame 3: Rtc: offset",
    );
    fails(
        checks(b"static storage").restore_with_newer_persistence(1, 2),
        "neither battery nor RTC changed",
    );
    for (at, newer) in [(1, 1), (2, 1), (0, 4)] {
        fails(
            checks(b"").restore_with_newer_persistence(at, newer),
            "at < newer",
        );
    }
    Ok(())
}

#[test]
fn rollback_replays_only_the_prediction_window_then_resumes_retained_steps() -> Result<(), CoreError>
{
    let prediction = [Frame::default(); 2];
    checks(b"input")
        .memory(&[Channel::Save, Channel::Rtc, Channel::System])
        .rollback(1, &prediction)?;
    checks(b"replay too far")
        .with_state()
        .rollback(0, &prediction)?;
    fails(
        checks(b"stop prediction").rollback(1, &prediction),
        "shutdown at prediction frame 2",
    );
    fails(
        checks(b"late rtc").rollback(1, &prediction[..1]),
        "rollback frame 3: Rtc: offset",
    );
    Ok(())
}

#[test]
fn rollback_requires_deterministic_state_and_a_real_correction() {
    let prediction = [Frame::default()];
    fails(
        Checks::<TestCounter<false, false>>::new(Content::None, &prediction)
            .rollback(0, &[Frame([1; FRAME_BYTES])]),
        "StateSupport::Deterministic",
    );
    fails(
        checks(b"no states").rollback(0, &prediction),
        "rollback state unavailable",
    );
    fails(
        checks(b"nondeterministic").rollback(1, &prediction),
        "rollback frame 0: serialized state differs",
    );
    fails(checks(b"").rollback(1, &[]), "different predicted input");
    fails(
        checks(b"").rollback(1, &[Frame([2; FRAME_BYTES])]),
        "different predicted input",
    );
    fails(checks(b"").rollback(3, &prediction), "beyond route length");
}

#[test]
fn rollback_compares_the_checkpoint_and_each_replayed_boundary_without_with_state() {
    let prediction = [Frame::default(); 2];
    fails(
        checks(b"ignore state").rollback(1, &prediction),
        "rollback frame 1 checkpoint: serialized state differs",
    );
    for (fault, message) in [
        ("replay state", "serialized state differs"),
        ("replay audio", "Audio:"),
        ("replay save", "Save: offset"),
        ("replay rtc", "Rtc: offset"),
    ] {
        fails(
            checks(fault.as_bytes()).rollback(1, &prediction),
            &format!("rollback frame 2: {message}"),
        );
    }
}

#[test]
fn firmware_reaches_every_load_including_reset_and_restore() -> Result<(), CoreError> {
    let route = [Frame::default(); 3];
    let load = Load::content(Content::None);
    let configured = |load| Checks::<TestCounter<true>>::new(load, &route);
    let checks = configured(load);
    assert_eq!(
        checks.cold().unwrap_err().to_string(),
        "cold frame 0 reference: missing required firmware: boot.bin"
    );
    let checks = configured(load.firmware(&[("boot.bin", &[1])]));
    checks.cold()?;
    let checks = configured(load.firmware(&[("boot.bin", &[1]), ("extra.bin", &[2])]));
    checks.reset(1, Reset::KeepPersistence)?;
    checks.restore(1)?;
    checks.restore_with_newer_persistence(1, 2)?;
    checks.rejects_corruption(0, |bytes| bytes[0] = 0)?;
    checks.observed(&mut vec![])?;
    let invalid = configured(load.firmware(&[("boot.bin", &[1]), ("extra.bin", b"secret")]));
    assert_eq!(
        invalid.restore(1).unwrap_err().to_string(),
        "restore frame 0 reference: firmware extra.bin: expected 1 bytes, got 6"
    );
    Ok(())
}

#[test]
fn legacy_rejection_cannot_mask_a_broken_normal_hook() -> Result<(), CoreError> {
    let fault = b"broken normal hook";
    let invalidate = |bytes: &mut [u8]| bytes[0] = 0;
    fails(
        rejects_corruption(
            Load::content(Content::Bytes(fault)).build::<Counter>()?,
            invalidate,
        ),
        "mutated machine",
    );
    fails(
        checks(fault).rejects_corruption(1, invalidate),
        "mutated machine",
    );
    Ok(())
}

struct LiveCounter {
    system: LiveMemory,
    video: LiveMemory,
    fault: Vec<u8>,
}

impl Emulator for LiveCounter {
    const INFO: CoreInfo = Counter::INFO;
    const STATE_BYTES: usize = 2;
    const STATE_SUPPORT: StateSupport = StateSupport::Deterministic;

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            system: LiveMemory::new(1),
            video: LiveMemory::new(1),
            fault: match content {
                LoadContent::Bytes(bytes) => bytes.to_vec(),
                LoadContent::Path(_) => unreachable!(),
                LoadContent::None => vec![],
            },
        })
    }

    fn av_info(&self) -> AvInfo {
        MODE
    }

    fn memory_layout(&self) -> MemoryLayout {
        MemoryLayout {
            system: Some(self.system.clone()),
            video: Some(self.video.clone()),
            ..MemoryLayout::default()
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        if self.fault == b"reset" {
            self.system = LiveMemory::new(1);
        }
        self.system.cells()[0].set(0);
        self.video.cells()[0].set(0);
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if self.fault == b"prediction" && frame.joypad(0).0 == 0 {
            self.video = LiveMemory::new(1);
        }
        let value = self.system.cells()[0].get() + frame.joypad(0).0.to_le_bytes()[0];
        self.system.cells()[0].set(value);
        self.video.cells()[0].set(value);
        if self.fault == b"invalid layout" {
            self.system = LiveMemory::new(0);
        }
        Ok(Step::Continue)
    }

    fn serialize_for(&self, context: StateContext, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = if context == StateContext::Rollback {
            7
        } else {
            42
        };
        bytes[1] = self.system.cells()[0].get();
        Ok(())
    }

    fn unserialize_for(&mut self, context: StateContext, bytes: &[u8]) -> Result<(), CoreError> {
        let rollback = context == StateContext::Rollback;
        if bytes[0] != if rollback { 7 } else { 42 } {
            match self.fault.as_slice() {
                b"reject" => self.video = LiveMemory::new(1),
                b"partial video" => self.video.cells()[0].set(99),
                b"partial rollback" if rollback => self.system.cells()[0].set(99),
                _ => (),
            }
            return Err("invalid header".into());
        }
        if self.fault == b"restore" || (rollback && self.fault == b"rollback") {
            self.video = LiveMemory::new(1);
        }
        self.system.cells()[0].set(bytes[1]);
        self.video.cells()[0].set(bytes[1]);
        Ok(())
    }
}

fn live_checks(fault: &[u8]) -> Checks<'_, LiveCounter> {
    static ROUTE: [Frame; 3] = [Frame([1; FRAME_BYTES]); 3];
    Checks::new(Content::Bytes(fault), &ROUTE).memory(&[Channel::System, Channel::Vram])
}

#[test]
fn live_only_memory_and_context_only_states() -> Result<(), CoreError> {
    let checks = live_checks(b"").with_state();
    checks.cold()?;
    checks.reset(1, Reset::KeepPersistence)?;
    checks.restore(1)?;
    checks.rollback(1, &[Frame::default()])?;
    checks.rejects_corruption(1, |bytes| bytes[0] = 0)?;
    rejects_corruption(
        Load::content(Content::None).build::<LiveCounter>()?,
        |bytes| bytes[0] = 0,
    )
}

#[test]
fn live_allocations_must_survive_even_when_contents_match() {
    fails(live_checks(b"invalid layout").cold(), "empty live RAM view");
    fails(
        live_checks(b"prediction").rollback(1, &[Frame::default()]),
        "prediction frame 2: Vram live allocation changed",
    );
    fails(
        live_checks(b"reset").reset(1, Reset::KeepPersistence),
        "System live allocation changed",
    );
    fails(
        live_checks(b"restore").restore(1),
        "Vram live allocation changed",
    );
    fails(
        live_checks(b"rollback").rollback(1, &[Frame::default()]),
        "Vram live allocation changed",
    );
    fails(
        live_checks(b"reject").rejects_corruption(0, |bytes| bytes[0] = 0),
        "Vram live allocation changed",
    );
    fails(
        live_checks(b"partial video").rejects_corruption(1, |bytes| bytes[0] = 0),
        "Vram: offset",
    );
}

#[test]
fn rejection_uses_the_selected_machine_encoding() -> Result<(), CoreError> {
    use retroflux_test_host::conformance::rejects_corruption_for;
    let invalidate = |bytes: &mut [u8]| {
        assert_eq!(bytes[0], 7);
        bytes[0] = 0;
    };
    let rollback = StateContext::Rollback;
    fails(
        Checks::<TestCounter<false, false>>::new(Content::None, &[Frame::default()])
            .rejects_corruption_for(0, rollback, invalidate),
        "rollback state unavailable",
    );
    live_checks(b"").rejects_corruption_for(1, rollback, invalidate)?;
    fails(
        live_checks(b"partial rollback").rejects_corruption_for(1, rollback, invalidate),
        "mutated machine",
    );
    fails(
        rejects_corruption_for(
            Load::content(Content::Bytes(b"partial rollback")).build::<LiveCounter>()?,
            rollback,
            invalidate,
        ),
        "mutated machine",
    );
    checks(b"").rejects_corruption_for(1, rollback, |bytes| {
        assert_eq!(bytes, [42, 1]); // No SDK persistence suffix in the hook.
        bytes[0] = 0;
    })?;
    Ok(())
}

#[test]
fn same_session_allows_rewind_but_refuses_fresh_restore_before_load() -> Result<(), CoreError> {
    let route = [Frame::default(); 3];
    let checks = Checks::<TestCounter<true, false>>::new(Content::None, &route);
    fails(checks.restore(1), "SameSession");
    let checks = Checks::<TestCounter<true, false>>::new(
        Load::content(Content::None).firmware(&[("boot.bin", &[1])]),
        &route,
    );
    fails(checks.restore(1), "SameSession");
    checks.restore_with_newer_persistence(1, 2)
}

#[test]
fn corruption_probe_enforces_the_same_pixel_format_as_the_machine() {
    let checks = checks(b"wrong format");
    let message = "pixel submission does not match selected video output";
    fails(checks.cold(), message);
    fails(checks.rejects_corruption(0, |state| state[0] = 0), message);
}

#[test]
fn ordinary_restore_checks_the_destination_mode_before_decode() {
    let route = [Frame::default(); 3];
    let checks = Checks::<Counter>::new(Content::Bytes(b"dynamic AV"), &route);
    fails(checks.restore(1), "fresh load has an incompatible AV mode");
    fails(
        checks.restore_with_newer_persistence(0, 1),
        "advance ended in an incompatible AV mode",
    );
}

#[test]
fn rollback_rejects_an_incompatible_prediction_mode_before_decode() {
    fails(
        checks(b"dynamic AV").rollback(1, &[Frame::default()]),
        "rollback frame 1 checkpoint: prediction ended in an incompatible AV mode",
    );
}

#[test]
fn benchmark_verifies_the_second_power_on_not_the_timed_machine() -> Result<(), CoreError> {
    use retroflux_test_host::bench::{Inputs, replay_digest, run};

    // This counter alternates its initial tick on each construction.
    let load = Load::content(Content::Bytes(b"nondeterministic")).firmware(&[("boot.bin", &[1])]);
    let route = [Frame::default(); 2];
    let digest = || replay_digest::<TestCounter<true>>("counter", load, &route);
    let first = digest()?;
    let second = digest()?;
    assert_ne!(first, second);
    let report = run::<TestCounter<true>>("counter", load, Inputs::Replay(&route))?;
    assert_eq!(report.digest, second);
    assert_eq!(digest()?, first);
    Ok(())
}
