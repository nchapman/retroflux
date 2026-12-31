//! Expand RGB565 for an upside-down XRGB8888 display. The physical half-turn
//! applies to the whole scene, independently of the game's orientation.

use super::{Geometry, Rgb565Scaler, Scale, SoftwareVideo, surface_len};

impl super::SourcePixel for u16 {
    fn rgb565(self) -> u16 {
        self
    }
}

fn expand(input: &[impl super::SourcePixel], output: &mut [u32]) {
    for (&pixel, out) in input.iter().rev().zip(output) {
        let p = pixel.rgb565();
        let r = (p >> 8) as u8 & 0xf8;
        let g = (p >> 3) as u8 & 0xfc;
        let b = (p << 3) as u8;
        *out = u32::from_le_bytes([b | b >> 5, g | g >> 6, r | r >> 5, 255]);
    }
}

/// Retained scratch for a 180° RGB565 to XRGB8888 scanout. Never read back
/// display memory, even when adjacent rows are identical.
#[derive(Default)]
pub struct RotatedXrgb8888 {
    line: Vec<u32>,
}

/// A validated, borrowed display lock. Consume it once per draw.
pub struct Xrgb8888Target<'a> {
    size: (u32, u32),
    output: std::slice::ChunksMut<'a, u32>,
    line: &'a mut [u32],
}

impl RotatedXrgb8888 {
    /// Stride is in pixels. Padding on the final row is optional.
    pub fn target<'a>(
        &'a mut self,
        size: (u32, u32),
        dst: &'a mut [u32],
        stride: usize,
    ) -> Result<Xrgb8888Target<'a>, &'static str> {
        let len = surface_len(size, stride)?;
        let dst = dst.get_mut(..len).ok_or("short XRGB8888 surface")?;
        let width = size.0 as usize;
        self.line
            .try_reserve(width.saturating_sub(self.line.len()))
            .map_err(|_| "cannot allocate scanout row")?;
        self.line.resize(width, 0);
        Ok(Xrgb8888Target {
            size,
            output: dst.chunks_mut(stride),
            line: &mut self.line,
        })
    }
}

impl Xrgb8888Target<'_> {
    /// Convert a completed, top-down RGB565 scene, including any overlays.
    pub fn blit(self, src: &[u16], pitch: usize) -> Result<(), &'static str> {
        let len = surface_len(self.size, pitch)?;
        let src = src.get(..len).ok_or("short RGB565 surface")?;
        let width = self.line.len();
        let mut previous = None;
        for (input, output) in src.chunks(pitch).rev().zip(self.output) {
            let input = &input[..width];
            if previous != Some(input) {
                previous = Some(input);
                expand(input, self.line);
            }
            output[..width].copy_from_slice(self.line);
        }
        Ok(())
    }

    /// Fuse scaling and conversion for an uncomposited game frame.
    pub fn video(
        mut self,
        scaler: &mut Rgb565Scaler,
        video: &mut SoftwareVideo,
        geometry: Geometry,
        scale: Scale,
    ) -> Result<(), &'static str> {
        let (grid, image) = super::scaler::Grid::from_video(self.size, video, geometry, scale)?;
        // With no scaling or content rotation, expand directly from the
        // retained packed frame instead of staging every row in the scaler.
        if grid.one_to_one()
            && let crate::SoftwareImage::Rgb565(pixels) = image
        {
            for (src, dst) in pixels.chunks_exact(self.line.len()).rev().zip(self.output) {
                expand(src, dst);
            }
            return Ok(());
        }
        let mut valid = true;
        scaler.render(grid, image, |input, count| {
            if input.len() != self.line.len() || count > self.output.len() {
                valid = false;
            } else if count == 1 {
                expand(input, self.output.next().unwrap());
            } else {
                expand(input, self.line);
                for row in self.output.by_ref().take(count) {
                    row[..input.len()].copy_from_slice(self.line);
                }
            }
        })?;
        if !valid || self.output.len() != 0 {
            return Err("scaled rows do not match the display");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_matches_composed_scanout_on_retained_rotated_and_clipped_frames() {
        use crate::{Rgb565, frame_channel};
        use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};

        let (mut sender, mut frames) = frame_channel();
        frames.prefer_rgb565();
        let geometry = Geometry {
            width: 7,
            height: 5,
            aspect_ratio: Some(1.5),
        };
        let data: Vec<_> = (0..35u16)
            .map(|i| i.wrapping_mul(3793).to_ne_bytes())
            .collect();
        sender.submit_frame(VideoFrame {
            width: 7,
            height: 5,
            format: PixelFormat::Rgb565,
            pitch: 14,
            data: data.as_flattened(),
        });
        let mut scaler = Rgb565Scaler::default();
        let mut scanout = RotatedXrgb8888::default();
        for turns in 0..4 {
            sender.set_rotation(turns);
            sender.publish(geometry).unwrap();
            let (video, g) = frames.latest().unwrap();
            for size in [(7, 5), (20, 14), (4, 3)] {
                for scale in [
                    Scale::Native,
                    Scale::Integer,
                    Scale::Fit,
                    Scale::FitBase,
                    Scale::WholeRows,
                    Scale::Fullscreen,
                    Scale::Cropped,
                    Scale::CroppedBase,
                ] {
                    let mut logical = [0; 20 * 14];
                    Rgb565::new(size, &mut logical, 20)
                        .unwrap()
                        .video(video, g, scale, &mut scaler)
                        .unwrap();
                    let mut expected = [0xdead; 23 * 13 + 20];
                    let mut actual = expected;
                    scanout
                        .target(size, &mut expected, 23)
                        .unwrap()
                        .blit(&logical, 20)
                        .unwrap();
                    scanout
                        .target(size, &mut actual, 23)
                        .unwrap()
                        .video(&mut scaler, video, g, scale)
                        .unwrap();
                    assert_eq!(
                        actual, expected,
                        "size={size:?}, turns={turns}, scale={scale:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn streaming_repeats_full_width_lines_without_writing_padding() {
        use retroflux_core::{PixelFormat, VideoFrame, VideoSink};
        let mut scanout = RotatedXrgb8888::default();
        for width in [640, 752, 1083, 9] {
            let line: Vec<_> = (0..width as u16).collect();
            let mut actual = vec![0xdead; 2 * width + 3];
            let mut expected = actual.clone();
            let size = (width as u32, 2);
            let data: Vec<_> = line.iter().map(|p| p.to_ne_bytes()).collect();
            let mut source = SoftwareVideo::default();
            source.submit_frame(VideoFrame {
                width: size.0,
                height: 1,
                format: PixelFormat::Rgb565,
                pitch: 2 * width,
                data: data.as_flattened(),
            });
            let geometry = Geometry {
                width: size.0,
                height: 1,
                aspect_ratio: None,
            };
            scanout
                .target(size, &mut actual, width + 3)
                .unwrap()
                .video(
                    &mut Rgb565Scaler::default(),
                    &mut source,
                    geometry,
                    Scale::Fullscreen,
                )
                .unwrap();
            scanout
                .target(size, &mut expected, width + 3)
                .unwrap()
                .blit(&line.repeat(2), width)
                .unwrap();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn repeated_rows_refresh_on_a_single_changed_pixel() {
        let mut dst = [0; 8];
        RotatedXrgb8888::default()
            .target((2, 4), &mut dst, 2)
            .unwrap()
            .blit(&[1, 2, 1, 2, 1, 3, 1, 3], 2)
            .unwrap();
        assert_eq!(dst.map(|p| p & 255), [24, 8, 24, 8, 16, 8, 16, 8]);
    }

    #[test]
    fn invalid_layouts_are_rejected_before_writing() {
        let mut scanout = RotatedXrgb8888::default();
        let mut dst = [42; 5];
        for (size, stride) in [
            ((0, 2), 2),
            ((2, 0), 2),
            ((2, 2), 1),
            ((2, 2), 4),
            ((2, 2), usize::MAX),
        ] {
            assert!(scanout.target(size, &mut dst, stride).is_err());
        }
        for pitch in [1, 4, usize::MAX] {
            assert!(
                scanout
                    .target((2, 2), &mut dst, 3)
                    .unwrap()
                    .blit(&[0; 5], pitch)
                    .is_err()
            );
        }
        assert_eq!(dst, [42; 5]);
    }

    #[test]
    fn rotate_all_rgb565_values_with_independent_row_padding() {
        let mut src = vec![0; 259 * 255 + 256];
        let mut dst = vec![0; 261 * 255 + 256];
        for pixel in 0..=65535 {
            src[pixel / 256 * 259 + pixel % 256] = pixel as u16;
        }
        RotatedXrgb8888::default()
            .target((256, 256), &mut dst, 261)
            .unwrap()
            .blit(&src, 259)
            .unwrap();
        for (y, row) in dst.chunks(261).enumerate() {
            for (x, &value) in row[..256].iter().enumerate() {
                let p = (65535 - (y * 256 + x)) as u32;
                let r = (p >> 11) * 33 / 4;
                let g = ((p >> 5) & 63) * 65 / 16;
                let b = (p & 31) * 33 / 4;
                assert_eq!(value, 0xff00_0000 | r << 16 | g << 8 | b);
            }
            assert!(row[256..].iter().all(|&v| v == 0));
        }
    }
}
