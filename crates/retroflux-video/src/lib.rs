//! Headless capture, software pixel conversion and CPU or GPU presentation.

pub mod frame_shader;
pub mod notification;
#[cfg(feature = "gpu")]
mod presenter;
mod rgb565;
mod rotation;
pub use rotation::Rotation;
mod software;
pub mod surface;

#[cfg(feature = "gpu")]
pub use presenter::{AdapterPolicy, PassSize, Presenter, ShaderPass, software_adapter};
#[cfg(feature = "gpu")]
use retroflux_gpu::open_device;
pub use rgb565::{Rgb565, Rgb565Scaler, RotatedXrgb8888, Xrgb8888Target};
pub use software::channel::{FramePublisher, FrameReceiver, FrameTiming, frame_channel};
#[cfg(feature = "gles")]
pub use software::{GlesFrame, GlesReady};
pub use software::{Image as SoftwareImage, Scale, SoftwareVideo, Upload, Viewport};

use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

/// Keep only the latest frame, including any padding between rows.
#[derive(Default)]
pub struct FrameRecorder {
    last: Option<RecordedFrame>,
    presentations: usize,
}

struct RecordedFrame {
    data: Vec<u8>,
    width: u32,
    height: u32,
    pitch: usize,
    format: PixelFormat,
}

impl FrameRecorder {
    pub fn last_frame(&self) -> Option<VideoFrame<'_>> {
        self.last.as_ref().map(|frame| VideoFrame {
            data: &frame.data,
            width: frame.width,
            height: frame.height,
            pitch: frame.pitch,
            format: frame.format,
        })
    }

    pub fn presentations(&self) -> usize {
        self.presentations
    }
}

impl VideoSink for FrameRecorder {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        self.last = Some(RecordedFrame {
            data: frame.data.to_vec(),
            width: frame.width,
            height: frame.height,
            pitch: frame.pitch,
            format: frame.format,
        });
        self.presentations += 1;
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        if self.last.is_none() {
            return false;
        }
        self.presentations += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_needs_a_previous_frame() {
        let mut video = FrameRecorder::default();
        assert!(!video.repeat_frame());
        assert_eq!(video.presentations(), 0);
        assert_eq!(video.last_frame(), None);
    }

    #[test]
    fn repeat_preserves_borrowed_pixels_and_padded_pitch() {
        let mut video = FrameRecorder::default();
        let mut pixels = [1, 2, 0, 0, 3, 4];
        video.submit_frame(VideoFrame {
            data: &pixels,
            width: 1,
            height: 2,
            pitch: 4,
            format: PixelFormat::Rgb565,
        });
        pixels.fill(0);

        assert!(video.supports_repeat());
        assert!(video.repeat_frame());
        assert_eq!(video.presentations(), 2);
        let frame = video.last_frame().unwrap();
        assert_eq!(frame.data, &[1, 2, 0, 0, 3, 4]);
        assert_eq!(frame.pitch, 4);
    }
}
