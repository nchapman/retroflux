//! Bounded device playback and in-memory capture for headless runs.

#[cfg(any(feature = "device", feature = "simulation"))]
mod device;
#[cfg(any(feature = "device", feature = "simulation"))]
mod queue;
#[cfg(any(feature = "device", feature = "simulation"))]
mod resample;
#[cfg(any(feature = "device", feature = "simulation"))]
mod sound;

#[cfg(any(feature = "device", feature = "simulation"))]
pub use device::Output;
#[cfg(feature = "device")]
pub use device::output_devices;
#[cfg(any(feature = "device", feature = "simulation"))]
pub use queue::Stats;
#[cfg(any(feature = "device", feature = "simulation"))]
pub use sound::{Sound, SoundError, SoundStats};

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
