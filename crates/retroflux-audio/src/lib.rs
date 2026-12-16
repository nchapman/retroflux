//! Bounded device playback and in-memory capture for headless runs.

mod device;
mod queue;
mod resample;
pub use device::{Output, output_devices};
pub use queue::Stats;

use retroflux_core::{AudioSink, StereoSample};

#[derive(Default)]
pub struct AudioRecorder {
    samples: Vec<StereoSample>,
}

impl AudioRecorder {
    pub fn samples(&self) -> &[StereoSample] {
        &self.samples
    }
}

impl AudioSink for AudioRecorder {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        self.samples.extend_from_slice(samples);
        samples.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_stereo_frames_and_preserves_batch_order() {
        let mut audio = AudioRecorder::default();
        let a = StereoSample { left: -1, right: 1 };
        let b = StereoSample { left: 2, right: -2 };

        assert_eq!(audio.write_samples(&[a]), 1);
        assert_eq!(audio.write_samples(&[]), 0);
        assert_eq!(audio.write_samples(&[b, a]), 2);
        assert_eq!(audio.samples(), &[a, b, a]);
    }
}
