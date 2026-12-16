/// One frame of signed 16-bit stereo audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StereoSample {
    pub left: i16,
    pub right: i16,
}

/// Snapshot of the device queue before a step, in device-rate stereo frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioBuffer {
    pub queued: usize,
    pub capacity: usize,
    pub rate_hz: u32,
    pub running: bool,
}

pub trait AudioSink {
    /// None when not driving an audio device.
    fn buffer(&self) -> Option<AudioBuffer> {
        None
    }

    /// Return the number of stereo frames consumed, not the number of channels.
    #[must_use]
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize;
}
