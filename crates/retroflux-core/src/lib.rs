//! Platform-independent contracts between a running session and its host.

mod audio;
mod input;
mod video;

pub use audio::{AudioSink, StereoSample};
pub use input::{Control, Device, InputSource};
pub use video::{Geometry, PixelFormat, VideoFrame, VideoSink};

/// Complete configuration, including changes requested partway through a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvInfo {
    pub geometry: Geometry,
    pub frames_per_second: f64,
    pub sample_rate_hz: f64,
}

pub trait AvSink {
    /// Apply the whole configuration in submission order. On rejection, keep the old one.
    #[must_use]
    fn configure(&mut self, info: AvInfo) -> bool;
}

/// Services borrowed for a synchronous call, not retained between steps.
pub struct Host<'a> {
    pub video: &'a mut dyn VideoSink,
    pub audio: &'a mut dyn AudioSink,
    pub input: &'a mut dyn InputSource,
    pub av: &'a mut dyn AvSink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    Shutdown,
}

/// An already initialized session. A failure or shutdown ends the run.
pub trait Session {
    type Error;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, Self::Error>;
}
