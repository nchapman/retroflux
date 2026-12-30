use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Step,
};
use retroflux_test_host::TestHost;

struct Counter(u8);

impl Emulator for Counter {
    const INFO: CoreInfo = CoreInfo {
        name: "Counter",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const SAVE_RAM_BYTES: usize = 1;
    const RTC_BYTES: usize = 2;
    const STATE_BYTES: usize = 1;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(0))
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48_000.,
        }
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.0 = 0;
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.0 += 1;
        let ram = &frame.save_ram()[0];
        ram.set(ram.get() + 2);
        let rtc = &frame.rtc()[1];
        rtc.set(rtc.get() + 3);
        Ok(Step::Continue)
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = self.0;
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.0 = bytes[0];
        Ok(())
    }
}

#[test]
fn fresh_load_can_resume_an_earlier_snapshot_with_newer_battery_data() -> Result<(), CoreError> {
    let mut first = TestHost::<Counter>::load(Content::None)?;
    first.run_frames(1)?;
    let snapshot = first.capture_state()?;
    first.run_frames(1)?;
    let ram = first.save_ram()?;
    let rtc = first.rtc()?;
    drop(first);

    let mut resumed = TestHost::<Counter>::load(Content::None)?;
    resumed.restore_save_ram(&ram)?;
    resumed.restore_rtc(&rtc)?;
    assert!(resumed.av.changes().is_empty());
    resumed.restore_state(&snapshot)?;
    assert_eq!(resumed.av.changes().len(), 1);
    resumed.run_frames(1)?;
    assert_eq!(resumed.capture_state()?, [2]);
    assert_eq!(resumed.save_ram()?, [6]);
    assert_eq!(resumed.rtc()?, [0, 9]);
    Ok(())
}

#[test]
fn invalid_storage_and_snapshot_lengths_are_recoverable() -> Result<(), CoreError> {
    let mut host = TestHost::<Counter>::load(Content::None)?;
    assert!(host.restore_save_ram(&[1, 2]).is_err());
    assert!(host.restore_rtc(&[3]).is_err());
    assert_eq!(host.save_ram()?, [0]);
    assert_eq!(host.rtc()?, [0, 0]);
    assert!(host.restore_state(&[]).is_err());
    host.run_frames(1)?;
    assert_eq!(host.capture_state()?, [1]);
    assert_eq!(host.save_ram()?, [2]);
    assert_eq!(host.rtc()?, [0, 3]);
    Ok(())
}
