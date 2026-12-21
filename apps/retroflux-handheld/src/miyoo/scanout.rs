//! The Plus panel is mounted upside down. Read the logical frame backwards
//! so writes to display memory are contiguous and in increasing address order.

pub fn present(src: &[u16], pitch: usize, dst: &mut [u32], stride: usize, width: usize) {
    // Nearest-neighbor scaling repeats rows. Cache the converted line in
    // ordinary RAM rather than reading back from the hardware framebuffer.
    let mut line = [0; 640];
    let line = &mut line[..width];
    let mut previous = None;
    let rows = src.chunks(pitch).rev().zip(dst.chunks_mut(stride));
    for (input, output) in rows {
        let input = &input[..width];
        if previous != Some(input) {
            previous = Some(input);
            for (&pixel, out) in input.iter().rev().zip(&mut *line) {
                let p = u32::from(pixel);
                let r = p >> 11;
                let g = (p >> 5) & 63;
                let b = p & 31;
                let r = (r << 3) | (r >> 2);
                let g = (g << 2) | (g >> 4);
                let b = (b << 3) | (b >> 2);
                *out = 0xff00_0000 | (r << 16) | (g << 8) | b;
            }
        }
        output[..width].copy_from_slice(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
