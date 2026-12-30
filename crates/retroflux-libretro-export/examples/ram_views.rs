//! A no-content diagnostic core. Hold A to change a counter and its tile.

use retroflux_sdk::{
    AvInfo, Button, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Step,
};

struct Counter {
    work: [u8; 4],
    tiles: [u8; 2],
    increment: u8,
}

impl Emulator for Counter {
    const INFO: CoreInfo = CoreInfo {
        name: "RAM views",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "ram_increment",
        "Counter increment",
        "1",
        &["1", "2"],
    )];

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let mut machine = Self {
            work: [0; 4],
            tiles: [0; 2],
            increment: 1,
        };
        for &(key, value) in config.options() {
            machine.set_option(key, value)?;
        }
        Ok(machine)
    }

    fn set_option(&mut self, _: &str, value: &str) -> Result<(), CoreError> {
        self.increment = value.parse()?;
        Ok(())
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

    fn system_ram(&self) -> &[u8] {
        &self.work
    }

    fn video_ram(&self) -> &[u8] {
        &self.tiles
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.work.fill(0);
        self.tiles.fill(0);
        Ok(())
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        if frame.joypad(0).pressed(Button::A) {
            self.work[2] = self.work[2].wrapping_add(self.increment);
            self.tiles[1] = self.work[2] << 4;
        }
        Ok(Step::Continue)
    }
}

retroflux_libretro_export::export_core!(Counter, Xrgb1555);
