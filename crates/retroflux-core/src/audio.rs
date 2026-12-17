/// One native-endian signed 16-bit stereo frame, left then right, without padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct StereoSample {
    pub left: i16,
    pub right: i16,
}

impl StereoSample {
    /// Borrow stereo pairs without allocating or copying sample data.
    pub fn from_pairs(pairs: &[[i16; 2]]) -> &[Self] {
        bytemuck::must_cast_slice(pairs)
    }

    /// Borrow interleaved left/right channels without changing the frame count.
    pub fn as_pairs(samples: &[Self]) -> &[[i16; 2]] {
        bytemuck::must_cast_slice(samples)
    }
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
