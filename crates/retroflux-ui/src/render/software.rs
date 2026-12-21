use cosmic_text::SwashCache;

use super::{Atlas, Quad, SIDE, prepare};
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
    /// overlay exceeds 16,384 primitives or two 1024×1024 RGBA atlas pages.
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
        let prepared = prepare(&mut self.swash, ui, frame, 2)?;
        for (atlas, range) in prepared.batches {
            for quad in &prepared.quads[range] {
                draw_quad(pixels, stride, prepared.viewport, quad, &atlas);
            }
        }
        Ok(())
    }
}

fn draw_quad(pixels: &mut [u16], stride: usize, viewport: [u32; 2], quad: &Quad, atlas: &Atlas) {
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
                for (channel, sample) in color.iter_mut().zip(atlas.pixels[ty * SIDE as usize + tx])
                {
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
