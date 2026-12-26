//! The Plus panel is mounted upside down. Read the logical frame backwards
//! so writes to display memory are contiguous and in increasing address order.

// Onion currently uses the 640-wide Plus. Bound scratch by the widest
// supported Mini surface, independent of any extra SDL row padding.
const MAX_WIDTH: usize = 752;

fn expand(input: &[u16], output: &mut [u32]) {
    for (&p, out) in input.iter().rev().zip(output) {
        let r = (p >> 8) as u8 & 0xf8;
        let g = (p >> 3) as u8 & 0xfc;
        let b = (p << 3) as u8;
        *out = u32::from_le_bytes([b | b >> 5, g | g >> 6, r | r >> 5, 255]);
    }
}

/// The scaler supplies bottom-up rows. Never use display memory as the
/// source for a copy, even when adjacent rows are identical.
pub struct Rows<'a> {
    output: std::slice::ChunksMut<'a, u32>,
    line: [u32; MAX_WIDTH],
}

impl<'a> Rows<'a> {
    pub fn new(dst: &'a mut [u32], stride: usize) -> Self {
        Self {
            output: dst.chunks_mut(stride),
            line: [0; MAX_WIDTH],
        }
    }

    pub fn write(&mut self, input: &[u16], count: usize) {
        if count == 1 {
            expand(input, self.output.next().expect("row in display"));
        } else {
            let line = &mut self.line[..input.len()];
            expand(input, line);
            for row in self.output.by_ref().take(count) {
                row[..input.len()].copy_from_slice(line);
            }
        }
    }
}

pub fn present(src: &[u16], pitch: usize, dst: &mut [u32], stride: usize, width: usize) {
    // Scaling and large solid UI elements can repeat rows. Cache the line in
    // ordinary RAM rather than reading back from the hardware framebuffer.
    let mut line = [0; MAX_WIDTH];
    let line = &mut line[..width];
    let mut previous = None;
    let rows = src.chunks(pitch).rev().zip(dst.chunks_mut(stride));
    for (input, output) in rows {
        let input = &input[..width];
        if previous != Some(input) {
            previous = Some(input);
            expand(input, line);
        }
        output[..width].copy_from_slice(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_matches_composed_scanout_on_retained_rotated_and_clipped_frames() {
        use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
        use retroflux_video::{Rgb565, Rgb565Scaler, Scale, frame_channel};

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
        for turns in 0..4 {
            sender.set_rotation(turns);
            sender.publish(geometry).unwrap();
            let (video, g) = frames.latest().unwrap();
            for scale in [
                Scale::Native,
                Scale::Integer,
                Scale::Fit,
                Scale::Fullscreen,
                Scale::Cropped,
            ] {
                let size = (20, 14);
                let mut logical = [0; 20 * 14];
                Rgb565::new(size, &mut logical, 20)
                    .unwrap()
                    .video(video, g, scale, &mut scaler)
                    .unwrap();
                let mut expected = [0xdead; 23 * 13 + 20];
                let mut actual = expected;
                present(&logical, 20, &mut expected, 23, 20);
                let mut rows = Rows::new(&mut actual, 23);
                scaler
                    .rows_bottom_up(size, video, g, scale, |line, n| rows.write(line, n))
                    .unwrap();
                assert_eq!(actual, expected, "turns={turns}, scale={scale:?}");
            }
        }
    }

    #[test]
    fn streaming_repeats_full_width_lines_without_writing_padding() {
        for width in [640, 752] {
            let line: Vec<_> = (0..width as u16).collect();
            let mut actual = vec![0xdead; 2 * width + 3];
            let mut expected = actual.clone();
            Rows::new(&mut actual, width + 3).write(&line, 2);
            present(&line.repeat(2), width, &mut expected, width + 3, width);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn repeated_rows_refresh_on_a_single_changed_pixel() {
        let mut dst = [0; 8];
        present(&[1, 2, 1, 2, 1, 3, 1, 3], 2, &mut dst, 2, 2);
        assert_eq!(dst.map(|p| p & 255), [24, 8, 24, 8, 16, 8, 16, 8]);
    }

    #[test]
    fn rotate_all_rgb565_values_with_independent_row_padding() {
        let mut src = vec![0; 259 * 255 + 256];
        let mut dst = vec![0; 261 * 255 + 256];
        for pixel in 0..=65535 {
            src[pixel / 256 * 259 + pixel % 256] = pixel as u16;
        }
        present(&src, 259, &mut dst, 261, 256);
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
