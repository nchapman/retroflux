/// One frame of signed 16-bit stereo audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StereoSample {
    pub left: i16,
    pub right: i16,
}

pub trait AudioSink {
    /// Return the number of stereo frames consumed, not the number of channels.
    #[must_use]
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize;
}
