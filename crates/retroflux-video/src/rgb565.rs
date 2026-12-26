use retroflux_core::Geometry;

use crate::{Scale, SoftwareVideo, Viewport, notification};

#[cfg(test)]
mod tests;

mod scaler;
mod scanout;
pub use scanout::{RotatedXrgb8888, Xrgb8888Target};

fn surface_len((w, h): (u32, u32), stride: usize) -> Result<usize, &'static str> {
    let (width, height) = (w as usize, h as usize);
    if width == 0 || height == 0 || stride < width {
        return Err("invalid surface dimensions or stride");
    }
    stride
        .checked_mul(height - 1)
        .and_then(|offset| offset.checked_add(width))
        .ok_or("surface stride overflow")
}
pub use scaler::Rgb565Scaler;

/// A borrowed top-down surface of native-endian RGB565 pixels.
pub struct Rgb565<'a> {
    size: (u32, u32),
    pixels: &'a mut [u16],
    stride: usize,
}

impl<'a> Rgb565<'a> {
    /// `stride` is in pixels. Padding after the last row is optional.
    pub fn new(
        size: (u32, u32),
        pixels: &'a mut [u16],
        stride: usize,
    ) -> Result<Self, &'static str> {
        let len = surface_len(size, stride)?;
        let pixels = pixels.get_mut(..len).ok_or("short RGB565 surface")?;
        Ok(Self {
            size,
            pixels,
            stride,
        })
    }

    /// Clear to black without touching row padding.
    pub fn clear(&mut self) {
        for row in self.pixels.chunks_mut(self.stride) {
            row[..self.size.0 as usize].fill(0);
        }
    }

    /// Redraw even on repeats: a flip may have changed the destination buffer.
    pub fn video(
        &mut self,
        video: &mut SoftwareVideo,
        geometry: Geometry,
        scale: Scale,
        scaler: &mut Rgb565Scaler,
    ) -> Result<(), &'static str> {
        scaler.surface(self, video, geometry, scale)
    }

    fn repeat(&mut self, (w, h): (u32, u32), pixels: &[impl SourcePixel]) {
        let mut rows = self.pixels.chunks_mut(self.stride);
        let width = self.size.0 as usize;
        for src in pixels.chunks_exact(w as usize) {
            let row = &mut rows.next().unwrap()[..width];
            scale_row(src, row);
            for dst in rows.by_ref().take((self.size.1 / h - 1) as usize) {
                dst[..width].copy_from_slice(row);
            }
        }
    }

    /// Composite an opaque notice over the current surface.
    pub fn notification(&mut self, message: &str) -> Result<(), &'static str> {
        if !message.is_empty() {
            let (w, h, rgba) = notification::rasterize(message);
            // Keep glyphs independent of gameplay filtering and clipping.
            let rect = notification::viewport(self.size, (w, h));
            for y in 0..rect.height {
                let sy = (2 * y + 1) * h / (2 * rect.height);
                let first = (rect.y as usize + y as usize) * self.stride + rect.x as usize;
                for x in 0..rect.width {
                    let sx = (2 * x + 1) * w / (2 * rect.width);
                    self.pixels[first + x as usize] = rgba[(sy * w + sx) as usize].rgb565();
                }
            }
        }
        Ok(())
    }
}

trait SourcePixel: Copy {
    fn rgb565(self) -> u16;
}

impl SourcePixel for [u8; 2] {
    fn rgb565(self) -> u16 {
        u16::from_ne_bytes(self)
    }
}

impl SourcePixel for [u8; 4] {
    fn rgb565(self) -> u16 {
        let [r, g, b, _] = self;
        (u16::from(r & 0xf8) << 8) | (u16::from(g & 0xfc) << 3) | u16::from(b >> 3)
    }
}

fn scale_row(src: &[impl SourcePixel], dst: &mut [u16]) {
    let repeat = dst.len() / src.len();
    match repeat {
        1 => repeat_pixels::<1>(src, dst),
        2 => repeat_pixels::<2>(src, dst),
        3 => repeat_pixels::<3>(src, dst),
        4 => repeat_pixels::<4>(src, dst),
        _ => {
            for (d, &s) in dst.chunks_exact_mut(repeat).zip(src) {
                d.fill(s.rgb565());
            }
        }
    }
}

fn repeat_pixels<const N: usize>(src: &[impl SourcePixel], dst: &mut [u16]) {
    for (group, &pixel) in dst.as_chunks_mut::<N>().0.iter_mut().zip(src) {
        *group = [pixel.rgb565(); N];
    }
}
