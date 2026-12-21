use std::collections::HashSet;

use cosmic_text::SwashCache;

use super::{Image, Quad, SIDE, image_key, prepare};
use crate::{Frame, Ui};

/// Composites UI directly over a host-owned RGB565 surface.
pub struct SoftwareRenderer {
    swash: SwashCache,
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self {
            swash: SwashCache::new(),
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
        let mut images = prepared.images.into_iter().peekable();
        for (atlas, range) in prepared.batches {
            for index in range {
                let quad = &prepared.quads[index];
                if let Some((_, image)) = images.next_if(|&(i, _)| i == index) {
                    draw_image(pixels, stride, prepared.viewport, quad, image);
                } else {
                    draw_quad(
                        pixels,
                        stride,
                        prepared.viewport,
                        quad,
                        &atlas.pixels,
                        SIDE as usize,
                    );
                }
            }
        }
        Ok(())
    }
}

fn draw_image(pixels: &mut [u16], stride: usize, viewport: [u32; 2], quad: &Quad, image: &Image) {
    let src: &[[u8; 4]] = bytemuck::cast_slice(&image.pixels);
    let pitch = image.width as usize;
    if src.len() == 1 {
        let solid = Quad {
            radius: 0.,
            color: src[0],
            ..*quad
        };
        return draw_quad(pixels, stride, viewport, &solid, &[], 0);
    }
    if !quad
        .bounds
        .iter()
        .chain(&quad.visible)
        .all(|n| n.fract() == 0.)
    {
        return draw_quad(pixels, stride, viewport, quad, src, pitch);
    }
    let [left, top, width, height] = quad.bounds;
    let [x0, y0, x1, y1] = quad.visible;
    let start = x0 as usize;
    let end = (x1 as usize).min(viewport[0] as usize);
    let bottom = (y1 as usize).min(viewport[1] as usize);
    if start >= end {
        return;
    }
    let dx = (x0 - left) as u32;
    let dy = (y0 - top) as u32;
    let rows = (y0 as usize..bottom).enumerate();
    // At very large coordinates f32 can round a clipped edge past the
    // original box. Only walk contiguous rows if the entire span fits.
    if width == image.width as f32
        && height == image.height as f32
        && dx <= image.width
        && end - start <= (image.width - dx) as usize
        && dy <= image.height
        && rows.len() <= (image.height - dy) as usize
    {
        for (i, y) in rows {
            let offset = (dy as usize + i) * pitch + dx as usize;
            let dst = &mut pixels[y * stride + start..y * stride + end];
            for (pixel, &sample) in dst.iter_mut().zip(&src[offset..]) {
                composite(pixel, sample);
            }
        }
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
    for (i, y) in rows {
        let offset = nearest(dy, i, image.height, height as u32) * pitch;
        let dst = &mut pixels[y * stride + start..y * stride + end];
        for (pixel, &x) in dst.iter_mut().zip(&columns) {
            composite(pixel, src[offset + usize::from(x)]);
        }
    }
}

fn composite(pixel: &mut u16, [r, g, b, a]: [u8; 4]) {
    match a {
        0 => (),
        255 => {
            let channel = |c: u8, max| (u16::from(c) * max + 127) / 255;
            *pixel = channel(r, 31) << 11 | channel(g, 63) << 5 | channel(b, 31);
        }
        _ => *pixel = blend(*pixel, [r, g, b, a]),
    }
}

fn draw_quad(
    pixels: &mut [u16],
    stride: usize,
    viewport: [u32; 2],
    quad: &Quad,
    texels: &[[u8; 4]],
    pitch: usize,
) {
    let [x0, y0, x1, y1] = quad.visible;
    let [left, top, width, height] = quad.bounds;
    let start = x0.floor() as usize;
    let end = (x1.ceil() as usize).min(viewport[0] as usize);
    if start >= end || quad.color[3] == 0 {
        return;
    }
    let radius = quad.radius.min(width.min(height) * 0.5);
    let solid = radius == 0.0 && quad.visible.iter().all(|n| n.fract() == 0.0);
    for y in y0.floor() as usize..(y1.ceil() as usize).min(viewport[1] as usize) {
        let row = &mut pixels[y * stride + start..y * stride + end];
        // Most backgrounds and full-screen dimmers need no coverage math.
        if solid {
            if quad.color[3] == 255 {
                row.fill(blend(0, quad.color));
            } else {
                for pixel in row {
                    *pixel = blend(*pixel, quad.color);
                }
            }
            continue;
        }
        let y = y as f32;
        let overlap_y = (y + 1.0).min(y1) - y.max(y0);
        let dy = y + 0.5 - top;
        for (x, pixel) in (start..end).zip(row) {
            let x = x as f32;
            let dx = x + 0.5 - left;
            let mut coverage = ((x + 1.0).min(x1) - x.max(x0)) * overlap_y;
            let mut color = quad.color;
            if radius < 0.0 {
                // Sample relative to the unclipped box, never a neighboring region.
                let [u, v, w, h] = quad.atlas;
                let tx = u as usize + (dx * w / width).clamp(0.0, w - 1.0) as usize;
                let ty = v as usize + (dy * h / height).clamp(0.0, h - 1.0) as usize;
                for (channel, sample) in color.iter_mut().zip(texels[ty * pitch + tx]) {
                    *channel = ((u16::from(*channel) * u16::from(sample) + 127) / 255) as u8;
                }
            } else if radius > 0.0 {
                // Signed distance to a rounded box, as in ui.wgsl.
                let qx = radius - dx.min(width - dx);
                let qy = radius - dy.min(height - dy);
                let distance = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                    + qx.max(qy).min(0.0)
                    - radius;
                coverage = coverage.min((0.5 - distance).max(0.0));
            }
            color[3] = (f32::from(color[3]) * coverage + 0.5) as u8;
            if color[3] != 0 {
                *pixel = blend(*pixel, color);
            }
        }
    }
}

fn blend(dst: u16, [r, g, b, a]: [u8; 4]) -> u16 {
    // Straight alpha, rounding only once to the destination channel depth.
    let alpha = u32::from(a);
    let channel = |src: u8, shift: u32, max: u32| {
        let old = (u32::from(dst) >> shift) & max;
        let sum = u32::from(src) * max * alpha + old * 255 * (255 - alpha);
        const SCALE: u32 = 255 * 255;
        ((sum + SCALE / 2) / SCALE) as u16
    };
    channel(r, 11, 31) << 11 | channel(g, 5, 63) << 5 | channel(b, 0, 31)
}

#[cfg(test)]
mod tests;
