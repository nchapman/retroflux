use std::cell::Cell;

use retroflux_core::{AudioSink, InputSource, PixelFormat, VideoFrame, VideoSink};

use crate::{Control, CoreError, StereoSample};

/// Packed rows in native byte order. Format determines the pixel word type.
pub enum Pixels<'a, const W: usize, const H: usize> {
    Rgb565(&'a [[u16; W]; H]),
    Xrgb1555(&'a [[u16; W]; H]),
    Xrgb8888(&'a [[u32; W]; H]),
}

/// Frame-scoped services. Input is already polled and stays stable for this call.
pub struct FrameContext<'a> {
    pub(crate) battery: &'a [Cell<u8>],
    pub(crate) input: &'a dyn InputSource,
    pub(crate) audio: &'a mut dyn AudioSink,
    pub(crate) video: &'a mut dyn VideoSink,
}

impl FrameContext<'_> {
    /// Battery-backed bytes shared with the frontend between frames.
    pub fn save_ram(&self) -> &[Cell<u8>] {
        self.battery
    }

    pub fn input(&self, port: u32, control: Control) -> i16 {
        self.input.state(port, control)
    }

    /// A short write is an error rather than silently dropping stereo frames.
    pub fn write_audio(&mut self, samples: &[StereoSample]) -> Result<(), CoreError> {
        let written = self.audio.write_samples(samples);
        if written != samples.len() {
            return Err(
                format!("audio sink accepted {written} of {} frames", samples.len()).into(),
            );
        }
        Ok(())
    }

    pub fn present<const W: usize, const H: usize>(&mut self, pixels: Pixels<'_, W, H>) {
        const { assert!(W > 0 && H > 0 && W <= u32::MAX as usize && H <= u32::MAX as usize) };
        let (format, data): (_, &[u8]) = match pixels {
            Pixels::Rgb565(rows) => (
                PixelFormat::Rgb565,
                bytemuck::cast_slice(rows.as_flattened()),
            ),
            Pixels::Xrgb1555(rows) => (
                PixelFormat::Xrgb1555,
                bytemuck::cast_slice(rows.as_flattened()),
            ),
            Pixels::Xrgb8888(rows) => (
                PixelFormat::Xrgb8888,
                bytemuck::cast_slice(rows.as_flattened()),
            ),
        };
        self.video.submit_frame(VideoFrame {
            data,
            width: W as u32,
            height: H as u32,
            pitch: data.len() / H,
            format,
        });
    }
}
