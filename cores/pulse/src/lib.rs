//! Pulse: a deterministic test machine with a moving scan bar and a stereo tone.
//! No external assets or wall clock. The default build only draws software
//! pixels. Enable `gl`, `vulkan` or `gles` to also offer direct GPU rendering.
//! `gles` alone uses ES 2.0. Explicit `gles30`, `gles31`, `gles32` features
//! instead offer the selected tiers, highest first.

#[cfg(feature = "gl")]
#[allow(unsafe_code)]
mod gl;
#[cfg(feature = "gles")]
#[allow(unsafe_code)]
mod gles;
#[cfg(feature = "vulkan")]
#[allow(unsafe_code)]
mod vk;

use retroflux_sdk::{
    AvInfo, Button, Control, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry,
    LoadConfig, LoadContent, Output, PixelFormat, Pixels, Renderers, Step, StereoSample, Video,
};

const WIDTH: usize = 16;
const HEIGHT: usize = 8;
const FPS: usize = 60;
const SAMPLE_RATE: usize = 48_000;

/// Hold this control to move left and invert the tone.
pub const REVERSE: Control = Button::B.control();

// Only the picture crosses the renderer boundary, never the machine itself.
struct Bar {
    column: usize,
    reverse: bool,
}

impl Bar {
    fn present_rgb565(&self, frame: &mut FrameContext<'_>) -> Result<(), CoreError> {
        let mut pixels = [[0; WIDTH]; HEIGHT];
        for row in &mut pixels {
            row[self.column] = if self.reverse { 0xf800 } else { 0x07e0 };
        }
        frame.present(Pixels::Rgb565(&pixels))
    }
}

const DISPLAY: Renderers<Bar> = {
    let display = Renderers::new();
    #[cfg(feature = "gl")]
    let display = display.with::<retroflux_graphics::gl::GlContext, gl::PulseGl>();
    #[cfg(feature = "vulkan")]
    let display = display.with::<retroflux_graphics::vulkan::VkContext, vk::PulseVk>();
    #[cfg(feature = "gles")]
    let display = gles::register(display);
    display.or_pixels(PixelFormat::Rgb565)
};

// Exercise synchronous GPU work independently of the final picture. Only a
// discontinuity warrants stalling the CPU for the result.
#[cfg(any(feature = "gl", feature = "vulkan", feature = "gles"))]
fn probe(frame: &mut FrameContext<'_>, column: usize) -> Result<(), CoreError> {
    let word = 0x5055_4c00 | column as u32;
    let result = frame.with_renderer(&DISPLAY, |mut access| {
        if !access.invalidated() {
            return Ok(None);
        }
        #[cfg(feature = "gl")]
        if let Some((renderer, context)) =
            access.get::<retroflux_graphics::gl::GlContext, gl::PulseGl>()
        {
            return renderer.probe(context, word).map(Some);
        }
        #[cfg(feature = "vulkan")]
        if let Some((renderer, context)) =
            access.get::<retroflux_graphics::vulkan::VkContext, vk::PulseVk>()
        {
            return renderer.probe(context, word).map(Some);
        }
        #[cfg(feature = "gles")]
        return gles::probe(&mut access, word).map(Some);
        #[cfg(not(feature = "gles"))]
        Err("unknown Pulse renderer".into())
    })?;
    if let Some(actual) = result
        && actual != word
    {
        return Err(format!("Pulse GPU probe: expected {word:#x}, got {actual:#x}").into());
    }
    Ok(())
}

pub struct Pulse {
    start: usize,
    column: usize,
    stride: usize,
}

impl Emulator for Pulse {
    // For software-only cores use Video::software(PixelFormat::Rgb565) instead.
    const VIDEO: Video = DISPLAY.video();
    const INFO: CoreInfo = CoreInfo {
        name: "Pulse",
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["pulse"],
        supports_no_content: true,
    };

    // A frame counter in battery memory is independent of time travel.
    const SAVE_RAM_BYTES: usize = 1;
    const STATE_BYTES: usize = 1;
    // unserialize validates the whole snapshot before assigning the column.
    const ATOMIC_RESTORE: bool = true;
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "pulse_stride",
        "Columns per frame",
        "1",
        &["1", "2"],
    )];

    fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        self.stride = match (key, value) {
            ("pulse_stride", "1") => 1,
            ("pulse_stride", "2") => 2,
            _ => return Err("invalid Pulse stride".into()),
        };
        Ok(())
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        let [column] = bytes else {
            return Err("invalid Pulse state size".into());
        };
        *column = self.column as u8;
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let [column] = bytes else {
            return Err("invalid Pulse state size".into());
        };
        if usize::from(*column) >= WIDTH {
            return Err("invalid Pulse column".into());
        }
        self.column = usize::from(*column);
        Ok(())
    }

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let start = match content {
            LoadContent::None => 0,
            LoadContent::Bytes([column]) if usize::from(*column) < WIDTH => usize::from(*column),
            _ => return Err("expected a one-byte starting column in 0..16".into()),
        };
        let mut pulse = Self {
            start,
            column: start,
            stride: 1,
        };
        for &(key, value) in config.options() {
            pulse.set_option(key, value)?;
        }
        Ok(pulse)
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
        let bar = Bar {
            column: self.column,
            reverse,
        };
        match frame.output() {
            Output::Hardware => {
                #[cfg(any(feature = "gl", feature = "vulkan", feature = "gles"))]
                probe(frame, bar.column)?;
                frame.render(&DISPLAY, &bar)?;
            }
            Output::Pixels => bar.present_rgb565(frame)?,
        }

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

        let counter = &frame.save_ram()[0];
        counter.set(counter.get().wrapping_add(1));
        let stride = if reverse {
            WIDTH - self.stride
        } else {
            self.stride
        };
        self.column = (self.column + stride) % WIDTH;
        Ok(Step::Continue)
    }

    fn reset(&mut self) -> Result<(), CoreError> {
        self.column = self.start;
        Ok(())
    }
}
