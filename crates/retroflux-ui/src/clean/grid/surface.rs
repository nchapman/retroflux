//! The two reusable tile backgrounds from Menu Studio's systemGrid.css.
//! Bake the inset edges and outer shadows once, not on every cursor move.
use super::{Canvas, Color, Rect, rect};
use std::{cell::RefCell, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
struct Surface {
    side: usize,
    pixel: f32,
    em: f32,
    focus: Option<Color>,
}

pub(super) fn draw<M>(canvas: &mut Canvas<'_, M>, tile: Rect, em: f32, focus: Option<Color>) {
    let scale = canvas.scale();
    let size = (tile.width * scale).round().max(1.);
    let side = (size as usize).min(400);
    let pixel = side as f32 / size;
    let key = Surface {
        side,
        pixel,
        em: (em * scale * pixel).min(side as f32 * 0.15),
        focus,
    };
    let pad = if focus.is_some() {
        (2.1 * key.em).ceil() as usize
    } else {
        0
    };
    let width = side + pad * 2;
    type Slot = Option<(Surface, Arc<[u8]>)>;
    thread_local! {
        static SURFACES: RefCell<[Slot; 2]> = const { RefCell::new([None, None]) };
    }
    let pixels = SURFACES.with_borrow_mut(|cache| {
        let slot = &mut cache[usize::from(focus.is_some())];
        if let Some((cached, pixels)) = slot
            && *cached == key
        {
            return pixels.clone();
        }
        let pixels = key.paint(width);
        *slot = Some((key, pixels.clone()));
        pixels
    });
    let inset = pad as f32 / (scale * pixel);
    let extent = size / scale + 2. * inset;
    canvas.gradient(
        rect(tile.x - inset, tile.y - inset, extent, extent),
        width as u32,
        width as u32,
        pixels,
    );
}

// A layer in premultiplied sRGB. Keep the faint glows at full precision
// until converting the finished composite to Canvas's straight alpha.
#[derive(Default)]
struct Layer([f32; 4]);

impl Layer {
    fn over(&mut self, Color(rgba): Color, opacity: f32) {
        let a = opacity * f32::from(rgba[3]) / 255.;
        for (dst, src) in self.0.iter_mut().zip([rgba[0], rgba[1], rgba[2], 255]) {
            *dst += (f32::from(src) - *dst) * a;
        }
    }

    fn rgba(self) -> [u8; 4] {
        let [r, g, b, a] = self.0;
        if a < 0.5 {
            return [0; 4];
        }
        let channel = |v: f32| (v * 255. / a).round() as u8;
        [channel(r), channel(g), channel(b), a.round() as u8]
    }
}

impl Surface {
    fn paint(self, width: usize) -> Arc<[u8]> {
        let side = self.side as f32;
        let center = width as f32 * 0.5;
        let radius = side * 0.10;
        let coord = |x: usize| x as f32 + 0.5 - center;
        // Signed distance from the edge, positive inside the rounded box.
        let inside = |x: f32, y: f32| {
            let dx = x.abs() - side * 0.4;
            let dy = y.abs() - side * 0.4;
            radius - dx.max(dy).min(0.) - (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt()
        };
        let coverage = |d: f32| (d + 0.5).clamp(0., 1.);
        let shadow = |dy: f32, blur_radius: f32| {
            let mut mask = vec![0; width * width];
            for (y, row) in mask.chunks_exact_mut(width).enumerate() {
                for (x, p) in row.iter_mut().enumerate() {
                    *p = (coverage(inside(coord(x), coord(y) - dy * self.em)) * 255.).round() as u8;
                }
            }
            // CSS box-shadow uses half the blur radius as standard deviation.
            super::blur(&mut mask, width, blur_radius * self.em * 0.5);
            mask
        };
        let shadows = self
            .focus
            .map(|accent| (accent, shadow(0.32, 1.05), shadow(0.12, 1.15)));
        let (dx, dy) = 25_f32.to_radians().sin_cos();
        let mut pixels = Vec::with_capacity(width * width * 4);
        for i in 0..width * width {
            let (x, y) = (coord(i % width), coord(i / width));
            let d = inside(x, y);
            let fill = coverage(d);
            let mut layer = Layer::default();
            if let Some((accent, dark, glow)) = &shadows {
                // Outer shadows stop at the border even for translucent tiles.
                layer.over(*accent, (1. - fill) * 0.12 * f32::from(glow[i]) / 255.);
                layer.over(
                    Color([8, 17, 33, 40]),
                    (1. - fill) * f32::from(dark[i]) / 255.,
                );
                layer.over(*accent, fill * 0.20);
            }
            // The 155-degree white glaze is above the tint, below inset edges.
            let t = 0.5 + (dx * x + dy * y) / ((dx + dy) * side);
            layer.over(Color::WHITE, fill * (20. - 10. * t) / 255.);
            if let Some(accent) = self.focus {
                layer.over(accent, fill - coverage(d - self.em * 0.11));
            } else {
                let highlight = (fill - coverage(inside(x, y - self.pixel))).max(0.);
                layer.over(Color([255, 255, 255, 8]), highlight);
                layer.over(Color([255, 255, 255, 18]), fill - coverage(d - self.pixel));
            }
            pixels.extend(layer.rgba());
        }
        pixels.into()
    }
}
