//! A machine counter plus two independent SDK-owned battery counters.
use retroflux_sdk::{
    AvInfo, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig, LoadContent, Step,
};

struct Guest {
    counter: u8,
    outcome: Outcome,
}

enum Outcome {
    Run,
    Shutdown,
    Fail,
    Panic,
}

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

    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let outcome = match content {
            LoadContent::Bytes(b"panic") => Outcome::Panic,
            LoadContent::Bytes(b"fail") => Outcome::Fail,
            LoadContent::Bytes(b"shutdown") => Outcome::Shutdown,
            _ => Outcome::Run,
        };
        Ok(Self {
            counter: 0,
            outcome,
        })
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
        println!("guest {} {} {}", self.counter, ram.get(), rtc.get());
        self.counter = self.counter.wrapping_add(1);
        ram.set(ram.get().wrapping_add(2));
        rtc.set(rtc.get().wrapping_add(3));
        match self.outcome {
            Outcome::Run => Ok(Step::Continue),
            Outcome::Shutdown => Ok(Step::Shutdown),
            Outcome::Fail => Err("save guest step error".into()),
            Outcome::Panic => panic!("save guest panic"),
        }
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = self.counter;
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.counter = bytes[0];
        Ok(())
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.counter = 0;
        Ok(())
    }
}

retroflux_libretro_export::export_core!(Guest, Xrgb1555);
