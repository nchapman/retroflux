use audioadapter_buffers::direct::InterleavedSlice;
use retroflux_core::StereoSample;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, calculate_cutoff,
};

const MAX_CORRECTION: f64 = 0.005;

pub(crate) struct Converter {
    resampler: Async<f32>,
    input: Vec<[f32; 2]>,
    filled: usize,
    output: Vec<[f32; 2]>,
}

impl Converter {
    pub(crate) fn new(input_hz: f64, output_hz: u32) -> Result<Self, String> {
        if !(8_000.0..=192_000.0).contains(&input_hz) {
            return Err(format!("input rate {input_hz} Hz outside 8000..=192000 Hz"));
        }
        if !(8_000..=192_000).contains(&output_hz) {
            return Err(format!(
                "output rate {output_hz} Hz outside 8000..=192000 Hz"
            ));
        }

        let ratio = f64::from(output_hz) / input_hz;
        let chunk = (input_hz * 0.003).round() as usize;
        // Keep the transition band proportional to the lower Nyquist frequency.
        // Rubato scales the cutoff for downsampling, but not the number of taps.
        let taps = 128;
        let length = (taps as f64 / ratio.min(1.0)).ceil() as usize;
        let window = WindowFunction::BlackmanHarris;
        // The filter stays fixed even when the output rate is corrected downwards.
        let cutoff = calculate_cutoff::<f64>(taps, window) * (1.0 - MAX_CORRECTION);
        let params = SincInterpolationParameters::new(length, window)
            .f_cutoff(cutoff as f32)
            .interpolation(SincInterpolationType::Linear);
        let resampler = Async::new_sinc(
            ratio,
            // Round outward so Rubato's reciprocal lower bound includes -0.5%.
            (1.0 / (1.0 - MAX_CORRECTION)).next_up(),
            &params,
            chunk,
            2,
            FixedAsync::Input,
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            input: vec![[0.0; 2]; chunk],
            filled: 0,
            output: vec![[0.0; 2]; resampler.output_frames_max()],
            resampler,
        })
    }

    /// Ramp to a fractional change from the nominal output rate over the next chunk.
    pub(crate) fn set_correction(&mut self, correction: f64) -> Result<(), String> {
        if !(-MAX_CORRECTION..=MAX_CORRECTION).contains(&correction) {
            return Err(format!(
                "audio rate correction {correction} outside ±{MAX_CORRECTION}"
            ));
        }
        self.resampler
            .set_resample_ratio_relative(1.0 + correction, true)
            .map_err(|error| error.to_string())
    }

    /// Preserve partial chunks across writes. Sinc overshoot is intentional;
    /// clamp only when converting the output for the device.
    pub(crate) fn write(
        &mut self,
        mut input: &[StereoSample],
        mut emit: impl FnMut(&[[f32; 2]]),
    ) -> Result<(), String> {
        let chunk = self.input.len();
        while !input.is_empty() {
            let count = input.len().min(chunk - self.filled);
            let (samples, rest) = input.split_at(count);
            for (frame, sample) in self.input[self.filled..].iter_mut().zip(samples) {
                *frame = [
                    f32::from(sample.left) / 32768.0,
                    f32::from(sample.right) / 32768.0,
                ];
            }
            self.filled += count;
            input = rest;
            if self.filled == chunk {
                let source = InterleavedSlice::new(self.input.as_flattened(), 2, chunk)
                    .map_err(|error| error.to_string())?;
                let capacity = self.output.len();
                let mut destination =
                    InterleavedSlice::new_mut(self.output.as_flattened_mut(), 2, capacity)
                        .map_err(|error| error.to_string())?;
                let (_, produced) = self
                    .resampler
                    .process_into_buffer(&source, &mut destination, None)
                    .map_err(|error| error.to_string())?;
                self.filled = 0;
                emit(&self.output[..produced]);
            }
        }
        Ok(())
    }

    /// Drop pending samples and filter history and return to the nominal rate.
    pub(crate) fn reset(&mut self) {
        self.filled = 0;
        self.resampler.reset();
    }
}

#[cfg(test)]
mod tests {
    mod comparison;

    use std::f64::consts::TAU;

    use super::*;

    fn tones(rate: usize, frames: usize, left: f64, right: f64) -> Vec<StereoSample> {
        (0..frames)
            .map(|i| {
                let phase = TAU * i as f64 / rate as f64;
                StereoSample {
                    left: (16384.0 * (phase * left).sin()).round() as i16,
                    right: (8192.0 * (phase * right).sin()).round() as i16,
                }
            })
            .collect()
    }

    fn collect(converter: &mut Converter, input: &[StereoSample]) -> Vec<[f32; 2]> {
        let mut output = Vec::new();
        converter
            .write(input, |frames| output.extend_from_slice(frames))
            .unwrap();
        output
    }

    #[test]
    fn equal_rate_impulse_crosses_a_chunk_boundary_without_leaking_or_repeating() {
        let mut converter = Converter::new(48000.0, 48000).unwrap();
        let chunk = converter.input.len();
        let mut input = vec![StereoSample { left: 0, right: 0 }; 4 * chunk];
        input[chunk - 1].left = 16384;
        let mut frames = collect(&mut converter, &input[..chunk]);
        frames.extend(collect(&mut converter, &input[chunk..]));
        let (peak, frame) = frames
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]))
            .unwrap();
        assert!(peak.abs_diff(chunk - 1 + converter.resampler.output_delay()) <= 1);
        assert!((0.4..0.5).contains(&frame[0]));
        assert!((frames.iter().map(|f| f[0]).sum::<f32>() - 0.5).abs() < 0.0001);
        assert!(frames.iter().all(|f| f[1] == 0.0));
        assert!(frames[2 * chunk..].iter().all(|f| f[0] == 0.0));
    }

    #[test]
    fn write_boundaries_do_not_change_the_stream() {
        let input = tones(44100, 5000, 1000.0, 700.0);
        let mut converter = Converter::new(44100.0, 48000).unwrap();
        let expected = collect(&mut converter, &input);
        assert!(!expected.is_empty());
        for size in [1, 37, 735] {
            converter.reset();
            let mut output = Vec::new();
            for samples in input.chunks(size) {
                converter
                    .write(samples, |frames| output.extend_from_slice(frames))
                    .unwrap();
                converter
                    .write(&[], |_| panic!("empty write emitted audio"))
                    .unwrap();
            }
            assert_eq!(output, expected);
        }
    }

    // Measure amplitude independent of filter delay over an integer number of cycles.
    fn amplitude(frames: &[[f32; 2]], channel: usize, hz: f64, rate: u32) -> f64 {
        let mut sin = 0.0;
        let mut cos = 0.0;
        for (i, frame) in frames.iter().enumerate() {
            let phase = TAU * i as f64 * hz / f64::from(rate);
            sin += f64::from(frame[channel]) * phase.sin();
            cos += f64::from(frame[channel]) * phase.cos();
        }
        2.0 * sin.hypot(cos) / frames.len() as f64
    }

    #[test]
    fn preserves_stereo_tones_and_level_at_extreme_and_common_ratios() {
        for (input, output) in [
            (8000, 192000),
            (192000, 8000),
            (44100, 48000),
            (48000, 44100),
        ] {
            let mut converter = Converter::new(input as f64, output).unwrap();
            let frames = collect(&mut converter, &tones(input, input / 10, 1000.0, 2000.0));
            let expected = output as usize / 10;
            assert!(frames.len().abs_diff(expected) < expected / 20);
            let steady = &frames[frames.len() - expected / 2..];
            assert!((amplitude(steady, 0, 1000.0, output) - 0.5).abs() < 0.001);
            assert!((amplitude(steady, 1, 2000.0, output) - 0.25).abs() < 0.001);
        }
    }

    #[test]
    fn downsampling_preserves_passband_and_rejects_aliases() {
        let mut converter = Converter::new(192000.0, 8000).unwrap();
        let frames = collect(&mut converter, &tones(192000, 19200, 3400.0, 4100.0));
        let steady = &frames[frames.len() - 400..];
        assert!(amplitude(steady, 0, 3400.0, 8000) > 0.49);
        assert!(steady.iter().all(|frame| frame[1].abs() < 0.0001));
    }

    #[test]
    fn correction_reversals_preserve_phase_across_partial_writes() {
        // Quadrature makes a skipped or repeated sample visible even at a peak.
        let input: Vec<_> = (0..4800)
            .map(|i| {
                let phase = TAU * f64::from(i) / 48.0;
                StereoSample {
                    left: (16384.0 * phase.cos()).round() as i16,
                    right: (16384.0 * phase.sin()).round() as i16,
                }
            })
            .collect();
        let mut converter = Converter::new(48000.0, 48000).unwrap();
        let mut frames = Vec::new();
        for (i, samples) in input.chunks(337).enumerate() {
            converter
                .set_correction([0.005, -0.005, 0.0][i % 3])
                .unwrap();
            frames.extend(collect(&mut converter, samples));
        }
        for pair in frames[144..].windows(2) {
            let [x, y] = pair[0];
            let [u, v] = pair[1];
            let advance = (x * v - y * u).atan2(x * u + y * v);
            assert!((advance - std::f32::consts::TAU / 48.0).abs() < 0.001);
        }
    }

    #[test]
    fn corrections_are_relative_to_nominal_and_change_output_count() {
        let mut converter = Converter::new(48000.0, 48000).unwrap();
        let input = tones(48000, 14400, 500.0, 1000.0);
        for correction in [0.005, -0.005, -0.005, 0.0] {
            converter.set_correction(correction).unwrap();
            let frames = collect(&mut converter, &input);
            let expected = input.len() as f64 * (1.0 + correction);
            assert!((frames.len() as f64 - expected).abs() < 4.0);
        }
    }

    #[test]
    fn full_scale_steps_keep_sinc_overshoot_for_device_clamping() {
        let mut converter = Converter::new(24000.0, 48000).unwrap();
        let step = vec![
            StereoSample {
                left: i16::MIN,
                right: i16::MAX
            };
            720
        ];
        let frames = collect(&mut converter, &step);
        assert!(frames.iter().any(|frame| frame[0] < -1.0 && frame[1] > 1.0));
        let last = frames.last().unwrap();
        assert!((last[0] + 1.0).abs() < 0.00001);
        assert!((last[1] - 32767.0 / 32768.0).abs() < 0.00001);
    }

    #[test]
    fn reset_discards_history_partial_chunk_and_correction() {
        let input = tones(48000, 5000, 700.0, 1500.0);
        let mut converter = Converter::new(48000.0, 44100).unwrap();
        let expected = collect(&mut converter, &input);
        converter.set_correction(0.005).unwrap();
        collect(&mut converter, &input);
        converter.reset();
        assert_eq!(collect(&mut converter, &input), expected);
    }

    #[test]
    fn rejects_invalid_rates_and_corrections() {
        for rate in [7999.99, 192000.01, f64::NAN, f64::INFINITY] {
            assert!(Converter::new(rate, 48000).is_err());
        }
        for rate in [0, 7999, 192001] {
            assert!(Converter::new(48000.0, rate).is_err());
        }
        let mut converter = Converter::new(44100.5, 48000).unwrap();
        for correction in [-0.0051, 0.0051, f64::NAN, f64::INFINITY] {
            assert!(converter.set_correction(correction).is_err());
        }
    }
}
