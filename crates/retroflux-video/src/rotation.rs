use retroflux_core::Geometry;

use crate::{Scale, Viewport};

/// Counter-clockwise quarter turns from the core's top-down image to the display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rotation(u32);

impl Rotation {
    pub const fn new(turns: u32) -> Self {
        Self(turns % 4)
    }

    pub const fn turns(self) -> u32 {
        self.0
    }

    pub fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.0 % 2 == 1 { (h, w) } else { (w, h) }
    }

    pub fn fit(
        self,
        surface: (u32, u32),
        frame: (u32, u32),
        geometry: Geometry,
        scale: Scale,
    ) -> Option<Viewport> {
        Viewport::oriented(surface, self.size(frame), geometry, scale, self.0 % 2 == 1)
    }

    /// Map an in-bounds displayed pixel back to its index in a packed source.
    pub(crate) fn source_index(self, (w, h): (u32, u32), x: u32, y: u32) -> usize {
        let (x, y) = match self.0 {
            1 => (w - 1 - y, x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (y, h - 1 - x),
            _ => (x, y),
        };
        y as usize * w as usize + x as usize
    }

    /// Append an unfiltered screenshot or nearest-neighbor thumbnail, without UI.
    pub fn append_rgba(
        self,
        source: (u32, u32),
        rgba: &[u8],
        output: (u32, u32),
        image: &mut Vec<u8>,
    ) -> Option<()> {
        let (w, h) = self.size(source);
        let (ow, oh) = output;
        if [w, h, ow, oh].contains(&0) || rgba.len() != w.checked_mul(h)?.checked_mul(4)? as usize {
            return None;
        }
        image
            .try_reserve_exact(ow.checked_mul(oh)?.checked_mul(4)? as usize)
            .ok()?;
        if self.0 == 0 && source == output {
            image.extend_from_slice(rgba);
            return Some(());
        }
        let sample = |i, n, dest| (u64::from(i) * u64::from(n) / u64::from(dest)) as u32;
        for y in 0..oh {
            let sy = sample(y, h, oh);
            for x in 0..ow {
                let offset = self.source_index(source, sample(x, w, ow), sy) * 4;
                image.extend_from_slice(&rgba[offset..offset + 4]);
            }
        }
        Some(())
    }

    /// Column-major map from centered, Y-up clip positions to texture offsets.
    /// Invert the source row *after* rotation for bottom-left GLES textures.
    pub fn texture_matrix(self, bottom_left: bool) -> [f32; 4] {
        let y = if bottom_left { -0.5 } else { 0.5 };
        match self.0 {
            1 => [0., y, 0.5, 0.],
            2 => [-0.5, 0., 0., y],
            3 => [0., -y, -0.5, 0.],
            _ => [0.5, 0., 0., -y],
        }
    }

    /// The common frame shader uses the triangle number to select its UV map.
    pub fn first_vertex(self) -> u32 {
        self.0 * 3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_turns_invert_display_aspect_and_scale_oriented_pixels() {
        let geometry = Geometry {
            width: 320,
            height: 240,
            aspect_ratio: Some(2.),
        };
        for turns in [1, 3] {
            let rotation = Rotation::new(turns);
            let fit = |geometry, scale| {
                rotation
                    .fit((800, 720), (320, 200), geometry, scale)
                    .unwrap()
            };
            assert_eq!(
                fit(geometry, Scale::Fit),
                Viewport {
                    x: 220,
                    y: 0,
                    width: 360,
                    height: 720
                }
            );
            assert_eq!(
                fit(geometry, Scale::Integer),
                Viewport {
                    x: 200,
                    y: 40,
                    width: 400,
                    height: 640
                }
            );
            assert_eq!(
                fit(geometry, Scale::WholeRows),
                Viewport {
                    x: 240,
                    y: 40,
                    width: 320,
                    height: 640
                }
            );
            let geometry = Geometry {
                aspect_ratio: None,
                ..geometry
            };
            assert_eq!(
                fit(geometry, Scale::Fit),
                Viewport {
                    x: 130,
                    y: 0,
                    width: 540,
                    height: 720
                }
            );
        }
    }

    #[test]
    fn gles_clip_matrix_composes_source_origin_after_each_turn() {
        for turns in 0..4 {
            let rotation = Rotation::new(turns);
            for flip in [false, true] {
                let [a, b, c, d] = rotation.texture_matrix(flip);
                for y in 0..2 {
                    for x in 0..2 {
                        let (px, py) = (2. * x as f32 - 1., 1. - 2. * y as f32);
                        let u = (a * px + c * py + 0.5) as usize;
                        let v = (b * px + d * py + 0.5) as usize;
                        assert_eq!(
                            rotation.source_index((2, 2), x, y),
                            u + 2 * if flip { 1 - v } else { v }
                        );
                    }
                }
            }
        }
    }
}
