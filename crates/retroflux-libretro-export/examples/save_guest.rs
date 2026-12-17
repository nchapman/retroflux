//! A machine counter plus two independent SDK-owned battery counters.
use retroflux_sdk::{AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, Step};

struct Guest(u8);

impl Emulator for Guest {
    const INFO: CoreInfo = CoreInfo {
        name: "Save guest",
        version: "1",
        extensions: &["diag"],
        supports_no_content: false,
    };
    const SAVE_RAM_BYTES: usize = 1;
    const RTC_BYTES: usize = 1;
    const STATE_BYTES: usize = 1;

    fn load(_: Content<'_>) -> Result<Self, CoreError> {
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
            sample_rate_hz: 48000.,
        }
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let ram = &frame.save_ram()[0];
        let rtc = &frame.rtc()[0];
        println!("guest {} {} {}", self.0, ram.get(), rtc.get());
        self.0 = self.0.wrapping_add(1);
        ram.set(ram.get().wrapping_add(2));
        rtc.set(rtc.get().wrapping_add(3));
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

    fn reset(&mut self) {
        self.0 = 0;
    }
}

retroflux_libretro_export::export_core!(Guest, Xrgb1555);
