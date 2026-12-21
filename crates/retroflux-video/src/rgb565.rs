use retroflux_core::Geometry;

use crate::{Scale, SoftwareVideo, Viewport, notification};

#[cfg(test)]
mod tests;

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
        let (width, height) = (size.0 as usize, size.1 as usize);
        if width == 0 || height == 0 || stride < width {
            return Err("invalid RGB565 dimensions or stride");
        }
        let len = stride
            .checked_mul(height - 1)
            .and_then(|offset| offset.checked_add(width))
            .ok_or("RGB565 stride overflow")?;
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
        scanlines: bool,
    ) -> Result<(), &'static str> {
        let (w, h, rgba) = video
            .take_upload_if_needed(true)?
            .ok_or("no software video frame")?;
        let rect =
            Viewport::fit(self.size, (w, h), geometry, scale).ok_or("invalid video viewport")?;
        // Clear only the bars, not the pixels we're about to overwrite.
        for (y, row) in self.pixels.chunks_mut(self.stride).enumerate() {
            let row = &mut row[..self.size.0 as usize];
            if (rect.y..rect.y + rect.height).contains(&(y as u32)) {
                row[..rect.x as usize].fill(0);
                row[(rect.x + rect.width) as usize..].fill(0);
            } else {
                row.fill(0);
            }
        }
        self.blit(rect, (w, h), rgba.as_chunks::<4>().0, scanlines);
        Ok(())
    }

    /// Composite an opaque notice over the current surface.
    pub fn notification(&mut self, message: &str) -> Result<(), &'static str> {
        if !message.is_empty() {
            let (w, h, rgba) = notification::rasterize(message);
            self.blit(
                notification::viewport(self.size, (w, h)),
                (w, h),
                &rgba,
                false,
            );
        }
        Ok(())
    }

    fn blit(&mut self, rect: Viewport, (w, h): (u32, u32), rgba: &[[u8; 4]], scanlines: bool) {
        let strength = if scanlines {
            // frame.frag: fade out as the source approaches native resolution.
            let t = ((h as f32 / rect.height as f32 - 0.25) * 2.0).clamp(0.0, 1.0);
            0.24 * (1.0 - t * t * (3.0 - 2.0 * t))
        } else {
            0.0
        };
        let rows = self
            .pixels
            .chunks_mut(self.stride)
            .skip(rect.y as usize)
            .take(rect.height as usize);
        let mut previous: Option<(usize, &[u16])> = None;
        for (y, row) in rows.enumerate() {
            let dst = &mut row[rect.x as usize..(rect.x + rect.width) as usize];
            // Keep pixel centers exact even at nearest-neighbor ties. SoftwareVideo
            // limits source dimensions to at most 64M texels.
            let position = (2 * y as u64 + 1) * u64::from(h);
            let span = 2 * u64::from(rect.height);
            let sy = (position / span) as usize;
            if let Some((last, pixels)) = previous
                && last == sy
            {
                dst.copy_from_slice(pixels);
                continue;
            }
            let src = &rgba[sy * w as usize..(sy + 1) * w as usize];
            if strength == 0.0 {
                scale_row(src, dst, pack);
                previous = Some((sy, dst));
            } else {
                // The band is constant across a row. Round shaded channels to
                // RGBA8 with a fixed-point multiply before packing to 565.
                let phase = (position % span) as f32 / span as f32;
                let band = 0.5 - 0.5 * (std::f32::consts::TAU * phase).sin();
                let gain = ((1.0 - strength * band) * 65536.0).round() as u32;
                let shade = |c| ((u32::from(c) * gain + 32768) >> 16) as u8;
                scale_row(src, dst, |[r, g, b, _]| {
                    pack([shade(r), shade(g), shade(b), 255])
                });
            }
        }
    }
}

fn pack([r, g, b, _]: [u8; 4]) -> u16 {
    (u16::from(r & 0xf8) << 8) | (u16::from(g & 0xfc) << 3) | u16::from(b >> 3)
}

fn scale_row(src: &[[u8; 4]], dst: &mut [u16], convert: impl Fn([u8; 4]) -> u16) {
    let width = dst.len();
    if width.is_multiple_of(src.len()) {
        // Fixed-size stores for common handheld scales, one conversion per texel.
        let repeat = width / src.len();
        match repeat {
            1 => repeat_pixels::<1>(src, dst, convert),
            2 => repeat_pixels::<2>(src, dst, convert),
            3 => repeat_pixels::<3>(src, dst, convert),
            4 => repeat_pixels::<4>(src, dst, convert),
            _ => {
                for (d, &s) in dst.chunks_exact_mut(repeat).zip(src) {
                    d.fill(convert(s));
                }
            }
        }
        return;
    }
    // Advance floor((x + 0.5) * src.len() / width) without dividing per pixel.
    let step = src.len() / width;
    let remainder = src.len() % width;
    let mut index = (src.len() / 2) / width;
    let mut error = (src.len() / 2) % width;
    for pixel in dst {
        *pixel = convert(src[index]);
        index += step;
        error += remainder;
        if error >= width {
            error -= width;
            index += 1;
        }
    }
}

fn repeat_pixels<const N: usize>(
    src: &[[u8; 4]],
    dst: &mut [u16],
    convert: impl Fn([u8; 4]) -> u16,
) {
    for (group, &pixel) in dst.as_chunks_mut::<N>().0.iter_mut().zip(src) {
        *group = [convert(pixel); N];
    }
}
