#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Xrgb1555,
    Rgb565,
    Xrgb8888,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    /// The shape on screen, after any rotation. None means use the ratio of
    /// width to height, turned with the picture.
    pub aspect_ratio: Option<f32>,
}

/// Borrowed software pixels. Pitch is the distance in bytes between row starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoFrame<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub format: PixelFormat,
}

pub trait VideoSink {
    /// Optional producer device, owned by the host and borrowed on the session thread.
    fn graphics(&mut self) -> Option<&mut dyn crate::graphics::Graphics> {
        None
    }

    /// Request counter-clockwise quarter turns for display, not a change to
    /// source geometry or pixel layout. Raw sinks may decline the request.
    fn set_rotation(&mut self, _turns: u32) -> bool {
        false
    }

    /// Consume the pixels now or copy them before returning.
    fn submit_frame(&mut self, frame: VideoFrame<'_>);

    /// Opt into notifications instead of downloading hardware frames.
    /// Only for sinks that never need the image, e.g. presentation counters.
    fn accepts_without_pixels(&self) -> bool {
        false
    }

    /// Notify an opted-in sink of a new frame (not a repeat) after the
    /// producer has successfully completed required GPU synchronization.
    fn submit_without_pixels(&mut self) {}

    /// Offer an owned resource from a mutually supported graphics backend.
    /// Clone the resource before returning true. A sink that needs CPU pixels
    /// returns false and receives `submit_frame` instead. Keeping this boundary
    /// opaque lets the SDK and headless sinks stay graphics-API independent.
    fn submit_external(&mut self, _resource: &dyn std::any::Any) -> bool {
        false
    }

    /// Advertise only when the previous frame can be presented again.
    fn supports_repeat(&self) -> bool {
        false
    }

    /// False if unsupported or no previous frame is available.
    #[must_use]
    fn repeat_frame(&mut self) -> bool {
        false
    }
}
