use retroflux_core::{AudioSink, AvInfo, AvSink, StereoSample, VideoFrame, VideoSink};

/// Discard pixels, counting submissions and accepted repeats.
#[derive(Default)]
pub struct VideoCount(u64);

impl VideoCount {
    /// Total presentations, not emulation steps. Repeats need a prior submission.
    pub fn presentations(&self) -> u64 {
        self.0
    }
}

impl VideoSink for VideoCount {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {
        self.0 += 1;
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        if self.0 == 0 {
            return false;
        }
        self.0 += 1;
        true
    }
}

/// Consume every batch without storing audio.
#[derive(Default)]
pub struct AudioCount(u64);

impl AudioCount {
    /// Total stereo frames, counting each left/right pair once.
    pub fn samples(&self) -> u64 {
        self.0
    }
}

impl AudioSink for AudioCount {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        self.0 += samples.len() as u64;
        samples.len()
    }
}

/// Accept valid AV modes without accumulating configuration history.
#[derive(Default)]
pub struct LatestAv(Option<AvInfo>);

impl LatestAv {
    /// The last accepted mode, or `None` before configuration.
    pub fn current(&self) -> Option<AvInfo> {
        self.0
    }
}

impl AvSink for LatestAv {
    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }
        self.0 = Some(info);
        true
    }
}
