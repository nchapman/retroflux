//! Pulse: a deterministic test machine with a moving scan bar and a stereo tone.
//! No external assets, wall clock or platform APIs.

use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, Device, Emulator, FrameContext, Geometry,
    Pixels, Step, StereoSample,
};

const WIDTH: usize = 16;
const HEIGHT: usize = 8;
const FPS: usize = 60;
const SAMPLE_RATE: usize = 48_000;

/// Hold this control to move left and invert the tone.
pub const REVERSE: Control = Control {
    device: Device::Joypad,
    index: 0,
    id: 0,
};

pub struct Pulse {
    start: usize,
    column: usize,
}

impl Emulator for Pulse {
    const INFO: CoreInfo = CoreInfo {
        name: "Pulse",
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["pulse"],
        supports_no_content: true,
    };

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        let start = match content {
            Content::None => 0,
            Content::Bytes([column]) if usize::from(*column) < WIDTH => usize::from(*column),
            _ => return Err("expected a one-byte starting column in 0..16".into()),
        };
        Ok(Self {
            start,
            column: start,
        })
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: WIDTH as u32,
                height: HEIGHT as u32,
                aspect_ratio: None,
            },
            frames_per_second: FPS as f64,
            sample_rate_hz: SAMPLE_RATE as f64,
        }
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let reverse = frame.input(0, REVERSE) != 0;
        let mut pixels = [[0; WIDTH]; HEIGHT];
        for row in &mut pixels {
            row[self.column] = if reverse { 0xf800 } else { 0x07e0 };
        }
        frame.present(Pixels::Rgb565(&pixels));

        // Eight complete 480 Hz cycles per frame. Opposite channels expose channel swaps.
        let samples: [_; SAMPLE_RATE / FPS] = std::array::from_fn(|i| {
            let left = if (i % 100 < 50) ^ reverse {
                2048
            } else {
                -2048
            };
            StereoSample { left, right: -left }
        });
        frame.write_audio(&samples)?;

        let stride = if reverse { WIDTH - 1 } else { 1 };
        self.column = (self.column + stride) % WIDTH;
        Ok(Step::Continue)
    }

    fn reset(&mut self) {
        self.column = self.start;
    }
}
