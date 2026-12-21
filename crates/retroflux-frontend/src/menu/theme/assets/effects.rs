//! Bake static shader inputs once per cached image. ES-DE 0b2897d
//! resources/shaders/glsl/core.glsl adjusts source luminance before tinting.
use super::Size;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::menu::theme) struct Raster {
    pub target: [u32; 2],
    pub tint: u32,
    pub end: Option<u32>,
    pub vertical: bool,
    pub nearest: bool,
    pub contain: bool,
    pub flip: [bool; 2],
    pub saturation: f32,
    pub brightness: f32,
    pub radius: f32,
    pub tile: Option<[u32; 2]>,
}

impl Raster {
    pub fn new(target: [u32; 2], tint: u32, nearest: bool) -> Self {
        Self {
            target,
            tint,
            nearest,
            end: None,
            vertical: false,
            contain: false,
            flip: [false; 2],
            saturation: 1.,
            brightness: 0.,
            radius: 0.,
            tile: None,
        }
    }

    pub(super) fn apply(&self, size: &mut Size, pixels: &mut Vec<u8>) {
        if self.tile.is_some() && !self.target.contains(&0) {
            let area = Size::new(self.target, size.width as f32, size.height as f32);
            let mut tiled = Vec::with_capacity((area.width * area.height * 4) as usize);
            let src = pixels.as_chunks::<4>().0;
            for y in 0..area.height {
                let sy = y * self.target[1] / area.height % size.height;
                for x in 0..area.width {
                    let sx = x * self.target[0] / area.width % size.width;
                    tiled.extend_from_slice(&src[(sy * size.width + sx) as usize]);
                }
            }
            *pixels = tiled;
            *size = area;
        }
        let (w, h) = (size.width as usize, size.height as usize);
        let rgba = pixels.as_chunks_mut::<4>().0;
        if self.flip[1] {
            rgba.reverse();
        }
        if self.flip[0] != self.flip[1] {
            for row in rgba.chunks_exact_mut(w) {
                row.reverse();
            }
        }
        let adjustments = self.saturation != 1. || self.brightness != 0.;
        let tint = self.tint.to_be_bytes();
        if !adjustments && self.end.is_none() && self.radius == 0. {
            if self.tint != u32::MAX {
                for pixel in rgba {
                    multiply(pixel, tint);
                }
            }
            return;
        }
        let scale = if self.target == [0, 0] {
            1.
        } else {
            (super::RASTER_LIMIT as f32 / *self.target.iter().max().unwrap() as f32).min(1.)
        };
        let radius = (self.radius * scale).clamp(0., (w.min(h) as f32) * 0.5);
        for (i, pixel) in rgba.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            if adjustments {
                let [r, g, b, _] = pixel.map(f32::from);
                let gray = 0.299 * r + 0.587 * g + 0.114 * b;
                for v in &mut pixel[..3] {
                    *v = (gray + (*v as f32 - gray) * self.saturation + 76.5 * self.brightness)
                        .round() as u8;
                }
            }
            let color = if let Some(end) = self.end {
                let t = if self.vertical {
                    y / h as f32
                } else {
                    x / w as f32
                };
                let end = end.to_be_bytes();
                std::array::from_fn(|j| {
                    (tint[j] as f32 * (1. - t) + end[j] as f32 * t).round() as u8
                })
            } else {
                tint
            };
            multiply(pixel, color);
            if radius > 0. {
                let dx = radius - x.min(w as f32 - x);
                let dy = radius - y.min(h as f32 - y);
                if dx > 0. && dy > 0. {
                    let coverage = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.);
                    pixel[3] = (pixel[3] as f32 * coverage).round() as u8;
                }
            }
        }
    }
}

fn multiply(pixel: &mut [u8; 4], tint: [u8; 4]) {
    for (channel, factor) in pixel.iter_mut().zip(tint) {
        *channel = ((*channel as u16 * factor as u16 + 127) / 255) as u8;
    }
}

#[test]
fn repeated_flipped_pattern_and_horizontal_gradient() {
    let mut spec = Raster::new([4, 1], u32::MAX, false);
    spec.tile = Some([2, 1]);
    spec.flip = [true, false];
    spec.end = Some(0xffffff00);
    let mut pixels = vec![255, 0, 0, 255, 0, 0, 255, 255];
    let mut size = Size::new([2, 1], 2., 1.);
    spec.apply(&mut size, &mut pixels);
    assert_eq!(
        pixels,
        [0, 0, 255, 223, 255, 0, 0, 159, 0, 0, 255, 96, 255, 0, 0, 32]
    );
}
