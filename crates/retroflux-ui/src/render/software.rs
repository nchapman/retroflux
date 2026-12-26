use std::collections::HashSet;
use std::ops::Range;

use cosmic_text::SwashCache;

use super::{Image, Prepared, Quad, SIDE, image_key, prepare};
use crate::{Frame, Ui};

mod rgb565;

/// Renders UI onto an RGB565 surface or a transparent RGBA8 overlay.
pub struct SoftwareRenderer {
    swash: SwashCache,
    edges: Vec<usize>,
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self {
            swash: SwashCache::new(),
            edges: Vec::new(),
        }
    }
}

impl SoftwareRenderer {
    /// Draw at the top-left of `pixels`, using the frame's physical viewport.
    /// `stride` is in pixels; padding after the final row is optional. Blending
    /// uses ordinary UNORM values, as on a non-sRGB GPU target.
    ///
    /// Returns an error before drawing if the surface is too small or the
    /// overlay exceeds 16,384 primitives, two 1024×1024 glyph atlas pages,
    /// or two pages worth of distinct visible image pixels.
    pub fn draw<M>(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<M>,
        pixels: &mut [u16],
        stride: usize,
    ) -> Result<(), String> {
        let width = frame.viewport.width as usize;
        let height = frame.viewport.height as usize;
        if stride < width {
            return Err("UI stride is smaller than the viewport width".into());
        }
        let required = (height - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(width));
        if required.is_none_or(|n| n > pixels.len()) {
            return Err("RGB565 surface is too small for the UI viewport and stride".into());
        }
        let prepared = self.prepare(ui, frame)?;
        self.rasterize(prepared, pixels, stride, frame.aperture);
        Ok(())
    }

    /// Render the physical viewport as tightly packed, top-down premultiplied
    /// RGBA8 UNORM. Composite over video with ONE, ONE_MINUS_SRC_ALPHA.
    /// Untouched pixels are transparent black. The output is limited to 256 MiB
    /// in addition to the primitive, atlas and image limits of [`Self::draw`].
    pub fn draw_overlay<M>(&mut self, ui: &mut Ui, frame: &Frame<M>) -> Result<Vec<u8>, String> {
        let width = frame.viewport.width as usize;
        let height = frame.viewport.height as usize;
        let bytes = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n <= 256 * 1024 * 1024)
            .ok_or("UI overlay exceeds 256 MiB")?;
        let prepared = self.prepare(ui, frame)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(bytes)
            .map_err(|e| format!("Cannot allocate UI overlay: {e}"))?;
        pixels.resize(bytes, 0);
        self.rasterize(
            prepared,
            pixels.as_chunks_mut::<4>().0,
            width,
            frame.aperture,
        );
        Ok(pixels)
    }

    fn prepare<'a, M>(&mut self, ui: &mut Ui, frame: &'a Frame<M>) -> Result<Prepared<'a>, String> {
        // Bound instance storage as well as texture data on memory-limited hosts.
        if frame.paint.len() > 16_384 {
            return Err("UI exceeds software primitive budget".into());
        }
        let prepared = prepare(&mut self.swash, ui, frame, Some(2), false)?;
        let mut seen = HashSet::new();
        let mut remaining = 2 * SIDE * SIDE;
        for &(_, image) in &prepared.images {
            if seen.insert(image_key(image)) {
                remaining = remaining
                    .checked_sub(image.width * image.height)
                    .ok_or("UI exceeds software image budget")?;
            }
        }
        Ok(prepared)
    }

    fn rasterize<P: Pixel>(
        &mut self,
        prepared: Prepared<'_>,
        pixels: &mut [P],
        stride: usize,
        aperture: f32,
    ) {
        let mut surface =
            Surface::new(pixels, stride, prepared.viewport, aperture, &mut self.edges);
        let mut images = prepared.images.into_iter().peekable();
        for (atlas, range) in prepared.batches {
            for index in range {
                let quad = &prepared.quads[index];
                if let Some((_, image)) = images.next_if(|&(i, _)| i == index) {
                    draw_image(&mut surface, quad, image);
                } else {
                    draw_quad(&mut surface, quad, &atlas.pixels, SIDE as usize);
                }
            }
        }
    }
}

struct Surface<'a, P> {
    pixels: &'a mut [P],
    stride: usize,
    width: usize,
    height: usize,
    edges: &'a [usize],
}

impl<'a, P> Surface<'a, P> {
    fn new(
        pixels: &'a mut [P],
        stride: usize,
        [w, h]: [u32; 2],
        radius: f32,
        edges: &'a mut Vec<usize>,
    ) -> Self {
        let width = w as usize;
        let height = h as usize;
        edges.clear();
        if radius > 0. {
            // The first pixel center strictly inside the circle, mirrored
            // for the other edge. Compute once per row, not per primitive.
            edges.extend((0..height).map(|y| {
                let dy = y as f32 + 0.5 - h as f32 * 0.5;
                let chord = radius * radius - dy * dy;
                if chord > 0. {
                    (w as f32 * 0.5 + 0.5 - chord.sqrt()) as usize
                } else {
                    width
                }
            }));
        }
        Self {
            pixels,
            stride,
            width,
            height,
            edges,
        }
    }

    fn spans(
        &mut self,
        x: Range<usize>,
        rows: Range<usize>,
        mut paint: impl FnMut(usize, Range<usize>, &mut [P]),
    ) {
        let mut draw = |y: usize, span: Range<usize>| {
            let offset = y * self.stride;
            let dst = &mut self.pixels[offset + span.start..offset + span.end];
            paint(y, span, dst);
        };
        if self.edges.is_empty() {
            for y in rows {
                draw(y, x.clone());
            }
            return;
        }
        for y in rows {
            let edge = self.edges[y];
            if edge >= self.width.div_ceil(2) {
                draw(y, x.clone());
                continue;
            }
            if x.start < edge {
                draw(y, x.start..x.end.min(edge));
            }
            let right = self.width - edge;
            if x.end > right {
                draw(y, x.start.max(right)..x.end);
            }
        }
    }
}

fn draw_image<P: Pixel>(surface: &mut Surface<'_, P>, quad: &Quad, image: &Image) {
    let src: &[[u8; 4]] = bytemuck::cast_slice(&image.pixels);
    let pitch = image.width as usize;
    if image.rotation != [1., 0.] {
        return draw_rotated(surface, quad, image, src);
    }
    if src.len() == 1 && image.opacity == [1.; 2] {
        let solid = Quad {
            radius: 0.,
            color: src[0],
            ..*quad
        };
        return draw_quad(surface, &solid, &[], 0);
    }
    if !quad
        .bounds
        .iter()
        .chain(&quad.visible)
        .all(|n| n.fract() == 0.)
    {
        return draw_quad(surface, quad, src, pitch);
    }
    let [left, top, width, height] = quad.bounds;
    let [x0, y0, x1, y1] = quad.visible;
    let start = x0 as usize;
    let end = (x1 as usize).min(surface.width);
    let bottom = (y1 as usize).min(surface.height);
    if start >= end {
        return;
    }
    let dx = (x0 - left) as u32;
    let dy = (y0 - top) as u32;
    let rows = y0 as usize..bottom;
    // Reflections use the same column lookup and contiguous spans as artwork.
    // Only the source row and alpha change per scanline.
    let source_row = |row: usize| {
        if image.flip_y {
            image.height as usize - 1 - row
        } else {
            row
        }
    };
    let [a, b] = image.opacity;
    let slope = (b - a) / height;
    let opacity = |i: usize| a + slope * (dy as f32 + i as f32 + 0.5);
    // At very large coordinates f32 can round a clipped edge past the
    // original box. Only walk contiguous rows if the entire span fits.
    if width == image.width as f32
        && height == image.height as f32
        && dx <= image.width
        && end - start <= (image.width - dx) as usize
        && dy <= image.height
        && rows.len() <= (image.height - dy) as usize
    {
        surface.spans(start..end, rows, |y, span, dst| {
            let i = y - y0 as usize;
            let offset = source_row(dy as usize + i) * pitch + dx as usize + (span.start - start);
            composite_row(
                dst,
                src[offset..].iter().copied(),
                opacity(i),
                image.dither,
                span.start,
                y,
            );
        });
        return;
    }
    // Sample at pixel centers, relative to the unclipped box. Reuse the
    // horizontal lookup on every row instead of dividing for each pixel.
    let nearest = |offset: u32, i: usize, size: u32, extent: u32| {
        let center = (u64::from(offset) + i as u64) * 2 + 1;
        (center * u64::from(size) / (2 * u64::from(extent))).min(u64::from(size - 1)) as usize
    };
    let columns: Vec<u16> = (0..end - start)
        .map(|i| nearest(dx, i, image.width, width as u32) as u16)
        .collect();
    let input_row = |y: usize| {
        let offset = source_row(nearest(dy, y - y0 as usize, image.height, height as u32)) * pitch;
        &src[offset..offset + pitch]
    };
    // Don't scan a large texture to classify a small clipped draw.
    if image.dither
        && src.len() <= columns.len() * rows.len()
        && let Some(mut packed) = P::rgb565(surface)
        && rgb565::gradient(
            &mut packed,
            start..end,
            rows.clone(),
            src,
            &columns,
            input_row,
        )
    {
        return;
    }
    surface.spans(start..end, rows, |y, span, dst| {
        let i = y - y0 as usize;
        let input = input_row(y);
        let samples = columns[span.start - start..]
            .iter()
            .map(|&x| input[usize::from(x)]);
        composite_row(dst, samples, opacity(i), image.dither, span.start, y);
    });
}

// Anchor the 4x4 Bayer thresholds to output pixels, even when Reveal
// splits a scanline. Oppose green to red/blue to limit luma variation.
const BAYER: [[u16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn composite_row<P: Pixel>(
    dst: &mut [P],
    samples: impl Iterator<Item = [u8; 4]>,
    opacity: f32,
    dither: bool,
    x: usize,
    y: usize,
) {
    let pairs = dst.iter_mut().zip(samples);
    if dither {
        let thresholds = BAYER[y % 4];
        for (i, (pixel, sample)) in pairs.enumerate() {
            let bias = thresholds[(x + i) % 4] * 16 + 8;
            *pixel = pixel.dithered(sample, bias);
        }
    } else if opacity == 1. {
        for (pixel, sample) in pairs {
            *pixel = pixel.blend(sample);
        }
    } else {
        for (pixel, mut sample) in pairs {
            sample[3] = (f32::from(sample[3]) * opacity + 0.5) as u8;
            *pixel = pixel.blend(sample);
        }
    }
}

fn draw_rotated<P: Pixel>(
    surface: &mut Surface<'_, P>,
    quad: &Quad,
    image: &Image,
    src: &[[u8; 4]],
) {
    let [left, top, width, height] = quad.bounds;
    let [x0, y0, x1, y1] = quad.visible;
    let start = x0 as usize;
    let end = (x1 as usize).min(surface.width);
    if start >= end {
        return;
    }
    let [cos, sin] = image.rotation;
    let [a, b] = image.opacity;
    let pitch = image.width as usize;
    let last = image.height as usize - 1;
    let sx = image.width as f32 / width;
    let sy = image.height as f32 / height;
    let slope = (b - a) / height;
    let rows = y0 as usize..(y1 as usize).min(surface.height);
    surface.spans(start..end, rows, |y, span, row| {
        let dy = y as f32 + 0.5 - top;
        for (x, pixel) in span.zip(row) {
            // Inverse-map centers without accumulating error across the row.
            let dx = x as f32 + 0.5 - left;
            let u = dx * cos + dy * sin;
            let v = dy * cos - dx * sin;
            if u < 0. || u >= width || v < 0. || v >= height {
                continue;
            }
            let tx = ((u * sx) as usize).min(pitch - 1);
            let ty = ((v * sy) as usize).min(last);
            let ty = if image.flip_y { last - ty } else { ty };
            let mut sample = src[ty * pitch + tx];
            sample[3] = (f32::from(sample[3]) * (a + slope * v) + 0.5) as u8;
            *pixel = pixel.blend(sample);
        }
    });
}

trait Pixel: Copy + Default {
    fn blend(self, color: [u8; 4]) -> Self;

    fn rgb565<'a>(_surface: &'a mut Surface<'_, Self>) -> Option<Surface<'a, u16>> {
        None
    }

    // Only RGB565 needs quantization noise for gradients.
    fn dithered(self, color: [u8; 4], _bias: u16) -> Self {
        self.blend(color)
    }
}

impl Pixel for u16 {
    fn rgb565<'a>(surface: &'a mut Surface<'_, Self>) -> Option<Surface<'a, u16>> {
        Some(Surface {
            pixels: surface.pixels,
            ..*surface
        })
    }

    fn blend(self, [r, g, b, a]: [u8; 4]) -> Self {
        match a {
            0 => self,
            255 => {
                let channel = |c: u8, max| (u16::from(c) * max + 127) / 255;
                channel(r, 31) << 11 | channel(g, 63) << 5 | channel(b, 31)
            }
            _ => blend_biased(self, [r, g, b, a], 255 * 255 / 2),
        }
    }

    fn dithered(self, [r, g, b, a]: [u8; 4], bias: u16) -> Self {
        if a != 255 {
            return blend_biased(self, [r, g, b, a], u32::from(bias) * 255);
        }
        let rb = |v| (u16::from(v) * 31 + bias) / 255;
        let green = (u16::from(g) * 63 + (255 - bias)) / 255;
        rb(r) << 11 | green << 5 | rb(b)
    }
}

fn draw_quad<P: Pixel>(
    surface: &mut Surface<'_, P>,
    quad: &Quad,
    texels: &[[u8; 4]],
    pitch: usize,
) {
    let [x0, y0, x1, y1] = quad.visible;
    let [_, _, width, height] = quad.bounds;
    let start = x0.floor() as usize;
    let end = (x1.ceil() as usize).min(surface.width);
    if start >= end || quad.color[3] == 0 {
        return;
    }
    let radius = quad.radius.min(width.min(height) * 0.5);
    let solid = radius == 0.0 && quad.visible.iter().all(|n| n.fract() == 0.0);
    let rows = y0.floor() as usize..(y1.ceil() as usize).min(surface.height);
    // Amortize the table over larger fills. Beyond 2^24 the coverage
    // calculation can no longer distinguish adjacent pixel boundaries.
    if radius >= 0.
        && end.max(rows.end) <= 1 << 24
        && end - start >= 32
        && rows.len() >= 8
        && let Some(mut packed) = P::rgb565(surface)
    {
        return rgb565::solid(&mut packed, quad, radius, start..end, rows);
    }
    surface.spans(start..end, rows, |y, span, row| {
        // Most backgrounds and full-screen dimmers need no coverage math.
        if solid {
            if quad.color[3] == 255 {
                row.fill(P::default().blend(quad.color));
            } else {
                for pixel in row {
                    *pixel = pixel.blend(quad.color);
                }
            }
            return;
        }
        paint_span(quad, radius, texels, pitch, y, span.start, row);
    });
}

fn paint_span<P: Pixel>(
    quad: &Quad,
    radius: f32,
    texels: &[[u8; 4]],
    pitch: usize,
    y: usize,
    start: usize,
    row: &mut [P],
) {
    let [x0, y0, x1, y1] = quad.visible;
    let [left, top, width, height] = quad.bounds;
    let y = y as f32;
    let overlap_y = (y + 1.0).min(y1) - y.max(y0);
    let dy = y + 0.5 - top;
    for (x, pixel) in (start..).zip(row) {
        let x = x as f32;
        let dx = x + 0.5 - left;
        let mut coverage = ((x + 1.0).min(x1) - x.max(x0)) * overlap_y;
        let mut color = quad.color;
        if radius < 0.0 {
            // Sample relative to the unclipped box, never a neighboring region.
            let [u, v, w, h] = quad.atlas;
            let tx = u as usize + (dx * w / width).clamp(0.0, w - 1.0) as usize;
            let mut row = (dy * h / height).clamp(0.0, h - 1.0) as usize;
            if radius < -1. {
                let [_, _, a, b] = quad.transform;
                coverage *= a + (b - a) * (dy / height).clamp(0., 1.);
                if radius == -2. {
                    row = h as usize - 1 - row;
                }
            }
            let ty = v as usize + row;
            for (channel, sample) in color.iter_mut().zip(texels[ty * pitch + tx]) {
                *channel = ((u16::from(*channel) * u16::from(sample) + 127) / 255) as u8;
            }
        } else if radius > 0.0 {
            coverage = coverage.min(rounded_coverage(dx, dy, width, height, radius));
        }
        color[3] = (f32::from(color[3]) * coverage + 0.5) as u8;
        if color[3] != 0 {
            *pixel = pixel.blend(color);
        }
    }
}

fn rounded_coverage(dx: f32, dy: f32, width: f32, height: f32, radius: f32) -> f32 {
    // Signed distance to a rounded box, as in ui.wgsl.
    let qx = radius - dx.min(width - dx);
    let qy = radius - dy.min(height - dy);
    let distance =
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
    (0.5 - distance).max(0.0)
}

fn blend_biased(dst: u16, [r, g, b, a]: [u8; 4], bias: u32) -> u16 {
    // Straight alpha, rounding only once to the destination channel depth.
    let alpha = u32::from(a);
    let channel = |src: u8, shift: u32, max: u32| {
        let old = (u32::from(dst) >> shift) & max;
        let sum = u32::from(src) * max * alpha + old * 255 * (255 - alpha);
        const SCALE: u32 = 255 * 255;
        let rounding = if shift == 5 { SCALE - 1 - bias } else { bias };
        ((sum + rounding) / SCALE) as u16
    };
    channel(r, 11, 31) << 11 | channel(g, 5, 63) << 5 | channel(b, 0, 31)
}

impl Pixel for [u8; 4] {
    fn blend(self, [r, g, b, a]: [u8; 4]) -> Self {
        // Straight source over premultiplied destination. For the alpha channel
        // the source contribution is simply a, not a squared.
        let alpha = u16::from(a);
        let channel = |src: u8, old: u8| {
            ((u16::from(src) * alpha + u16::from(old) * (255 - alpha) + 127) / 255) as u8
        };
        [
            channel(r, self[0]),
            channel(g, self[1]),
            channel(b, self[2]),
            channel(255, self[3]),
        ]
    }
}

#[cfg(test)]
mod tests;
