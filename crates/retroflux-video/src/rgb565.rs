use retroflux_core::Geometry;

use crate::{Scale, SoftwareVideo, Viewport, notification};

#[cfg(test)]
mod tests;

/// Retain the horizontal nearest-neighbor map across surface locks. Integer
/// scales use fixed-size stores and need no table.
#[derive(Default)]
pub struct Rgb565Scaler {
    source_width: usize,
    columns: Vec<usize>,
}

impl Rgb565Scaler {
    fn columns(&mut self, source: usize, width: usize) -> &[usize] {
        if width.is_multiple_of(source) {
            return &[];
        }
        if self.source_width != source || self.columns.len() != width {
            self.source_width = source;
            self.columns.clear();
            self.columns.extend(centers(source, width));
        }
        &self.columns
    }
}

// floor((i + 0.5) * source / dest), including exact ties. Advance by the
// quotient and carry the remainder to avoid a division per output row.
fn centers(source: usize, dest: usize) -> impl Iterator<Item = usize> {
    let step = source / dest;
    let remainder = source % dest;
    let mut index = (source / 2) / dest;
    let mut error = (source / 2) % dest;
    (0..dest).map(move |_| {
        let current = index;
        index += step;
        error += remainder;
        if error >= dest {
            error -= dest;
            index += 1;
        }
        current
    })
}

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
        scaler: &mut Rgb565Scaler,
    ) -> Result<(), &'static str> {
        use crate::software::Image;
        let (w, h, image) = video.image()?;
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
        match image {
            Image::Rgb565(pixels) => self.blit(rect, (w, h), pixels, scaler),
            Image::Rgba(pixels) => self.blit(rect, (w, h), pixels, scaler),
        }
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
                &mut Rgb565Scaler::default(),
            );
        }
        Ok(())
    }

    fn blit(
        &mut self,
        rect: Viewport,
        (w, h): (u32, u32),
        pixels: &[impl SourcePixel],
        scaler: &mut Rgb565Scaler,
    ) {
        let columns = scaler.columns(w as usize, rect.width as usize);
        let rows = self
            .pixels
            .chunks_mut(self.stride)
            .skip(rect.y as usize)
            .take(rect.height as usize);
        let mut previous: Option<(usize, &[u16])> = None;
        for (row, sy) in rows.zip(centers(h as usize, rect.height as usize)) {
            let dst = &mut row[rect.x as usize..(rect.x + rect.width) as usize];
            if let Some((last, pixels)) = previous
                && last == sy
            {
                dst.copy_from_slice(pixels);
                continue;
            }
            let src = &pixels[sy * w as usize..(sy + 1) * w as usize];
            scale_row(src, dst, columns);
            previous = Some((sy, dst));
        }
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

fn scale_row(src: &[impl SourcePixel], dst: &mut [u16], columns: &[usize]) {
    if !columns.is_empty() {
        for (pixel, &x) in dst.iter_mut().zip(columns) {
            *pixel = src[x].rgb565();
        }
        return;
    }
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
