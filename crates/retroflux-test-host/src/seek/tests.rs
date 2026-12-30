use std::cell::Cell;
use std::path::PathBuf;

use retroflux_recording::Recording;
use retroflux_sdk::{
    Control, CoreInfo, CoreOption, Device, FrameContext, Geometry, LiveMemory, LoadConfig,
    LoadContent, MemoryLayout, StatePortability, UnixNanos,
};

use tempfile::TempDir;

use super::*;

const NORMAL: u8 = 0;
const NO_STATES: u8 = 1;
const CAPTURE_ERROR: u8 = 2;
const RESTORE_ERROR: u8 = 3;
const WRONG_STATE: u8 = 4;
const MISSING_AUDIO_PHASE: u8 = 5;
const MISSING_PIXELS: u8 = 6;
const CHANGED_MODE: u8 = 7;
const EARLY_EXIT: u8 = 8;
const STEP_ERROR: u8 = 9;
const NEEDS_BOOT: u8 = 10;
const SAME_SESSION: u8 = 11;
const READ_CLOCK: u8 = 12;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

struct Machine<const FAULT: u8> {
    ram: [u8; 2],
    stride: u8,
    phase: u8,
    restored: bool,
}

impl<const FAULT: u8> Emulator for Machine<FAULT> {
    const INFO: CoreInfo = CoreInfo {
        name: "test",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const STATE_PORTABILITY: StatePortability = if FAULT == SAME_SESSION {
        StatePortability::SameSession
    } else {
        StatePortability::Portable
    };
    const SAVE_RAM_BYTES: usize = 1;
    const RTC_BYTES: usize = 1;
    const STATE_BYTES: usize = if FAULT == NO_STATES { 0 } else { 3 };
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "stride",
        "Counter stride",
        "1",
        &["1", "2"],
    )];

    const FIRMWARE: &'static [retroflux_sdk::FirmwareRequirement] = if FAULT == NEEDS_BOOT {
        &[retroflux_sdk::FirmwareRequirement::required("boot.bin", 1)]
    } else {
        &[]
    };

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let mut stride: u8 = config.option("stride").unwrap().parse()?;
        if FAULT == NEEDS_BOOT {
            stride += config.firmware("boot.bin").unwrap()[0];
        }
        if FAULT == READ_CLOCK {
            stride += u8::try_from(config.clock().unix_seconds()?)?;
        }
        Ok(Self {
            ram: [0; 2],
            stride,
            phase: 0,
            restored: false,
        })
    }

    fn set_option(&mut self, _: &str, value: &str) -> Result<(), CoreError> {
        self.stride = value.parse()?;
        Ok(())
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.ram = [0; 2];
        self.phase = 0;
        self.restored = false;
        Ok(())
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: if FAULT == CHANGED_MODE && self.ram[0] >= 2 {
                50.0
            } else {
                60.0
            },
            sample_rate_hz: 48000.0,
        }
    }

    fn system_ram(&self) -> &[u8] {
        &self.ram
    }
    fn video_ram(&self) -> &[u8] {
        &self.ram[1..]
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        CALLS.set(CALLS.get() + 1);
        if self.restored && FAULT == STEP_ERROR {
            return Err("step failed".into());
        }
        self.ram[0] += 1;
        let n = self.ram[0];
        let axis = frame.input(
            3,
            Control {
                device: Device::Analog,
                index: 1,
                id: 1,
            },
        );
        let battery = &frame.save_ram()[0];
        battery.set(battery.get() + frame.joypad(2).0 as u8);
        let rtc = &frame.rtc()[0];
        if FAULT == READ_CLOCK {
            rtc.set(rtc.get() + u8::try_from(frame.clock().unix_seconds()?)?);
        } else {
            rtc.set(rtc.get() + (-axis) as u8);
        }
        self.ram[1] = battery.get() + rtc.get() + self.stride;
        if FAULT == CHANGED_MODE && n == 2 {
            assert!(frame.configure(self.av_info()));
        }
        assert!(!frame.repeat_frame());
        // A missing phase passes round-trip and memory checks. Only the
        // second frame after checkpoint 3 reveals it, then output reconverges.
        self.phase += 1;
        let pulse = if n == 5 { self.phase } else { 0 };
        let color = if FAULT == MISSING_PIXELS {
            pulse
        } else {
            self.ram[1]
        };
        frame.present_rgb565(&[color.into()], 1, 1, 1)?;
        let audio = if FAULT == MISSING_AUDIO_PHASE {
            pulse
        } else {
            0
        };
        frame.write_audio_pairs(&[[audio.into(), -1]])?;
        Ok(if n == 10 || (FAULT == EARLY_EXIT && n == 2) {
            Step::Shutdown
        } else {
            Step::Continue
        })
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        if FAULT == CAPTURE_ERROR {
            return Err("capture failed".into());
        }
        bytes[..2].copy_from_slice(&self.ram);
        if !matches!(FAULT, MISSING_PIXELS | MISSING_AUDIO_PHASE) {
            bytes[2] = self.phase;
        }
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if FAULT == RESTORE_ERROR {
            return Err("restore failed".into());
        }
        self.restored = true;
        self.ram.copy_from_slice(&bytes[..2]);
        self.phase = bytes[2];
        if FAULT == WRONG_STATE {
            self.ram[1] += 1;
        }
        Ok(())
    }
}

fn route(extension: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("input.{extension}"));
    let mut recording = Recording::create(&path, content_id(None::<&[u8]>).unwrap()).unwrap();
    for n in 1i16..=10 {
        let mut frame = Frame::default();
        frame.0[20] = n as u8;
        frame.0[38..].copy_from_slice(&(-n).to_le_bytes());
        recording.push(frame).unwrap();
    }
    recording.publish(10, |_| Ok(())).unwrap();
    (dir, path)
}

fn limits() -> Limits {
    Limits {
        interval: 3,
        ..Limits::default()
    }
}

type Index<const FAULT: u8 = NORMAL> = SeekIndex<'static, Machine<FAULT>>;

impl<O: retroflux_trace::timeline::Sink> retroflux_sdk::ObservedEmulator<O> for Machine<NORMAL> {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        sink: &mut O,
    ) -> Result<Step, CoreError> {
        use retroflux_trace::timeline::{Event, Kind, Record};
        let step = self.run_frame(frame)?;
        let n = self.ram[0];
        let bank = n % 2;
        let location = retroflux_sdk::MemoryRegion {
            name: "system",
            len: 2,
        }
        .location(bank.into())
        .unwrap();
        sink.observe(&Record {
            frame: n.into(),
            ticks: u64::from(n) * 10,
            event: Event::Bus {
                space: "cpu".into(),
                address: 65536,
                kind: Kind::Read,
                value: self.ram[usize::from(bank)],
                location: Some(location.into()),
            },
        })?;
        Ok(step)
    }
}

#[test]
fn observed_seek_omits_preroll_and_records_bank_at_access_time() {
    use retroflux_trace::timeline::{Event, Header, Reader, SCHEMA, Writer};
    let (_dir, path) = route("rfr");
    let mut cached = Index::<NORMAL>::build(&path, Content::None, &[], limits()).unwrap();
    let header = Header {
        schema: SCHEMA.into(),
        stream: "banked".into(),
        clock: "dots".into(),
        domain: "test".into(),
        request_id: "test".into(),
        count: 2,
    };
    let mut writer = Writer::new(Vec::new(), &header).unwrap();
    assert!(cached.observe(6, 5, &mut writer).is_err());
    let hit = cached.observe(5, 6, &mut writer).unwrap();
    assert_eq!((hit.skipped, hit.executed), (3, 3));
    assert_eq!(hit.diagnostic, cached.seek(6).unwrap().diagnostic);
    let bytes = writer.finish().unwrap();
    let banks: Vec<_> = Reader::new(bytes.as_slice())
        .unwrap()
        .map(|item| {
            let record = item.unwrap();
            let Event::Bus {
                location: Some(p), ..
            } = record.event
            else {
                panic!("missing mapping")
            };
            (record.frame, p.offset)
        })
        .collect();
    assert_eq!(banks, [(5, 1), (6, 0)]);
}

#[test]
fn random_seeks_match_fresh_power_on_and_count_real_steps() {
    let (_dir, path) = route("rfr");
    CALLS.set(0);
    let mut cached = Index::<NORMAL>::build(&path, Content::None, &[], limits()).unwrap();
    assert_eq!(cached.stats().steps, CALLS.get());
    assert_eq!(cached.stats().checkpoints, 3);
    let mut cold = Index::<NORMAL>::build(&path, Content::None, &[], Limits::default()).unwrap();
    assert_eq!(cold.stats().checkpoints, 0);
    std::fs::remove_file(path).unwrap();
    assert!(cached.seek(0).is_err());
    assert!(cached.seek(11).is_err());
    for n in [10, 3, 6, 1, 4, 9, 8, 10, 7, 2, 5] {
        CALLS.set(0);
        let hit = cached.seek(n).unwrap();
        assert_eq!(hit.executed, CALLS.get());
        assert_eq!(hit.skipped, (n - 1) / 3 * 3);
        assert_eq!(hit.executed + hit.skipped, n);
        assert_eq!(hit.diagnostic, cold.seek(n).unwrap().diagnostic);
        let sum = (n * (n + 1) / 2) as u8;
        assert_eq!(hit.diagnostic.save_ram, [sum]);
        assert_eq!(hit.diagnostic.rtc, [sum]);
        assert_eq!(hit.diagnostic.system_ram, [n as u8, 2 * sum + 1]);
    }
}

#[test]
fn content_input_and_options_are_bound_at_build() {
    let (_dir, path) = route("rfm");
    let (_other, compressed) = route("rfr");
    assert!(Index::<NORMAL>::build(&path, Content::Bytes(&[]), &[], limits()).is_err());
    let mut default = Index::<NORMAL>::build(&path, Content::None, &[], limits()).unwrap();
    let mut faster =
        Index::<NORMAL>::build(&compressed, Content::None, &[("stride", "2")], limits()).unwrap();
    assert_eq!(default.stats().checksum, faster.stats().checksum);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(Index::<NORMAL>::build(&path, Content::None, &[], limits()).is_err());
    assert_eq!(default.seek(8).unwrap().diagnostic.video_ram, [73]);
    assert_eq!(faster.seek(8).unwrap().diagnostic.video_ram, [74]);
}

#[test]
fn firmware_and_options_are_used_for_indexing_cold_and_restored_seeks() {
    let (_dir, path) = route("rfr");
    let options = &[("stride", "2")];
    assert!(Index::<NEEDS_BOOT>::build(&path, Content::None, options, limits()).is_err());
    let boot = [5];
    let files = [("boot.bin", boot.as_slice())];
    let mut index = SeekIndex::<Machine<NEEDS_BOOT>>::build_with_firmware(
        &path,
        Content::None,
        options,
        &files,
        limits(),
    )
    .unwrap();
    let cold = index.seek(1).unwrap();
    assert_eq!(cold.skipped, 0);
    assert_eq!(cold.diagnostic.video_ram, [9]);
    let restored = index.seek(8).unwrap();
    assert_eq!(restored.skipped, 6);
    assert_eq!(restored.diagnostic.video_ram, [79]);
}

#[test]
fn fixed_time_drives_load_and_rtc_steps_before_and_after_restore() {
    let (_dir, path) = route("rfr");
    let mut index = Index::<READ_CLOCK>::build_with_clock(
        &path,
        Content::None,
        &[("stride", "2")],
        &[],
        Some(FixedClock(UnixNanos(7_000_000_000))),
        limits(),
    )
    .unwrap();
    for (frame, skipped) in [(1, 0), (8, 6)] {
        let hit = index.seek(frame).unwrap();
        assert_eq!(hit.skipped, skipped);
        let rtc = 7 * frame as u8;
        assert_eq!(hit.diagnostic.rtc, [rtc]);
        let battery = hit.diagnostic.save_ram[0];
        assert_eq!(hit.diagnostic.video_ram, [battery + rtc + 2 + 7]);
    }
}

#[test]
fn budget_includes_observations_persistent_memory_and_state() {
    let (_dir, path) = route("rfr");
    let build = |max_bytes, interval| {
        Index::<NORMAL>::build(
            &path,
            Content::None,
            &[],
            Limits {
                max_bytes,
                interval,
            },
        )
    };
    let exact = 10 * size_of::<Entry>() + size_of::<Checkpoint>() + 3 + 1 + 1;
    assert!(build(0, 1).is_err());
    assert!(build(exact - 1, 1).is_err());
    assert!(build(exact, 0).is_err());
    let mut index = build(exact, 1).unwrap();
    assert_eq!(index.stats().interval, 5);
    assert_eq!(index.stats().retained_bytes, exact);
    assert_eq!(index.stats().checkpoints, 1);
    assert_eq!(index.seek(10).unwrap().skipped, 5);
}

#[test]
fn unsupported_capture_av_change_and_premature_shutdown_fail_build() {
    let (_dir, path) = route("rfr");
    fn rejected<const FAULT: u8>(path: &Path, reason: &str) {
        let err = Index::<FAULT>::build(path, Content::None, &[], limits())
            .err()
            .unwrap();
        assert!(err.to_string().contains(reason), "{err}");
    }
    rejected::<NO_STATES>(&path, "unsupported");
    rejected::<CAPTURE_ERROR>(&path, "capture failed");
    rejected::<CHANGED_MODE>(&path, "AV mode");
    rejected::<EARLY_EXIT>(&path, "shutdown");
}

#[test]
fn failed_restore_and_delayed_transient_divergence_invalidate_all_checkpoints() {
    let (_dir, path) = route("rfr");
    fn rejected<const FAULT: u8>(path: &Path, reason: &str) {
        let mut index = Index::<FAULT>::build(path, Content::None, &[], limits()).unwrap();
        let err = index.seek(6).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert!(
            index
                .seek(1)
                .unwrap_err()
                .to_string()
                .contains("invalidated")
        );
    }
    rejected::<RESTORE_ERROR>(&path, "restore failed");
    rejected::<STEP_ERROR>(&path, "step failed");
    rejected::<WRONG_STATE>(&path, "restore mismatch after frame 3");
    rejected::<MISSING_AUDIO_PHASE>(&path, "replay mismatch at frame 5");
    rejected::<MISSING_PIXELS>(&path, "replay mismatch at frame 5");
}

#[test]
fn wrong_but_round_trippable_checkpoints_fail_before_playback() {
    let (_dir, path) = route("rfm");
    for part in 0..3 {
        let mut index = Index::<NORMAL>::build(&path, Content::None, &[], limits()).unwrap();
        let checkpoint = &mut index.checkpoints[0];
        match part {
            0 => checkpoint.state[1] ^= 1,
            1 => checkpoint.save_ram[0] ^= 1,
            _ => checkpoint.rtc[0] ^= 1,
        }
        CALLS.set(0);
        let err = index.seek(4).unwrap_err();
        assert!(err.to_string().contains("restore mismatch"), "{err}");
        assert_eq!(CALLS.get(), 0);
    }
}

#[test]
fn same_session_states_are_rejected_before_replay_even_without_checkpoints() {
    let (_dir, path) = route("rfr");
    CALLS.set(0);
    let err = Index::<SAME_SESSION>::build(&path, Content::None, &[], Limits::default())
        .err()
        .unwrap();
    assert!(err.to_string().contains("same session"), "{err}");
    assert_eq!(CALLS.get(), 0);
}

struct Live<const FAULT: bool> {
    system: LiveMemory,
    video: LiveMemory,
    restored: bool,
}

impl<const FAULT: bool> Live<FAULT> {
    fn update(&self, n: u8) {
        self.system.cells()[0].set(n);
        self.video.cells()[4096].set(n + 10);
    }
}

impl<const FAULT: bool> Emulator for Live<FAULT> {
    const INFO: CoreInfo = Machine::<NORMAL>::INFO;
    const STATE_BYTES: usize = 1;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self {
            system: LiveMemory::new(1),
            video: LiveMemory::new(4097),
            restored: false,
        })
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

    fn memory_layout(&self) -> MemoryLayout {
        MemoryLayout {
            system: Some(self.system.clone()),
            video: Some(self.video.clone()),
            ..MemoryLayout::default()
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.update(0);
        self.restored = false;
        Ok(())
    }

    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let n = self.system.cells()[0].get() + 1;
        self.update(n);
        if FAULT && self.restored && n == 5 {
            self.video.cells()[4096].set(0);
        }
        Ok(Step::Continue)
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = self.system.cells()[0].get();
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.update(bytes[0]);
        self.restored = true;
        Ok(())
    }
}

#[test]
fn live_only_diagnostics_retain_snapshots_across_fresh_loads() {
    let (_dir, path) = route("rfr");
    let mut index = SeekIndex::<Live<false>>::build(&path, Content::None, &[], limits()).unwrap();
    let first = index.seek(1).unwrap().diagnostic;
    let restored = index.seek(8).unwrap().diagnostic;
    assert_eq!(first.system_ram, [1]);
    assert_eq!(first.video_ram[4096], 11);
    assert_eq!(restored.system_ram, [8]);
    assert_eq!(restored.video_ram[4096], 18);
}

#[test]
fn live_only_transient_video_ram_difference_changes_replay_hash() {
    let (_dir, path) = route("rfr");
    let mut index = SeekIndex::<Live<true>>::build(&path, Content::None, &[], limits()).unwrap();
    let err = index.seek(6).unwrap_err();
    assert!(
        err.to_string().contains("replay mismatch at frame 5"),
        "{err}"
    );
}
