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
        self.fit_with_limit(surface, frame, geometry, scale, [u32::MAX; 2])
    }

    /// Like fit, but fall back to the selected aspect's Fit mode when the
    /// full crop would exceed a device limit. The drawable itself must fit.
    pub fn fit_with_limit(
        self,
        surface: (u32, u32),
        frame: (u32, u32),
        geometry: Geometry,
        scale: Scale,
        limit: [u32; 2],
    ) -> Option<Viewport> {
        Viewport::oriented(
            surface,
            self.size(frame),
            geometry,
            scale,
            self.0 % 2 == 1,
            limit,
        )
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
            aspect_ratio: Some(0.5),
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
    fn reported_aspect_is_the_shape_on_screen_after_a_quarter_turn() {
        // MAME 2003-Plus running Galaga: a 288x224 raster turned to portrait.
        let galaga = Geometry {
            width: 288,
            height: 224,
            aspect_ratio: Some(3. / 4.),
        };
        for turns in [1, 3] {
            assert_eq!(
                Rotation::new(turns).fit((1920, 1080), (288, 224), galaga, Scale::Fit),
                Some(Viewport {
                    x: 555,
                    y: 0,
                    width: 810,
                    height: 1080
                })
            );
        }
    }

    #[test]
    fn crop_guard_compares_excess_in_display_axes() {
        let geometry = Geometry {
            width: 320,
            height: 240,
            aspect_ratio: None,
        };
        for turns in [1, 3] {
            let rotate = Rotation::new(turns);
            for scale in [Scale::Cropped, Scale::CroppedBase] {
                // Lose 240 rows, less than the turned base height (320).
                assert_eq!(
                    rotate.fit((720, 720), (320, 240), geometry, scale),
                    Some(Viewport {
                        x: 0,
                        y: -120,
                        width: 720,
                        height: 960
                    })
                );
                // A higher resolution frame doesn't change the base guard:
                // losing 240 columns now removes the entire turned base width.
                assert_eq!(
                    rotate.fit((720, 1080), (640, 480), geometry, scale),
                    Some(Viewport {
                        x: 0,
                        y: 60,
                        width: 720,
                        height: 960
                    })
                );
            }
        }
    }

    #[test]
    fn crop_limits_preserve_aspect_and_apply_only_to_the_current_draw() {
        let geometry = Geometry {
            width: 240,
            height: 160,
            aspect_ratio: Some(4. / 3.),
        };
        let picture = |scale, limit| {
            Rotation::default()
                .fit_with_limit((640, 480), (240, 160), geometry, scale, limit)
                .unwrap()
        };
        // Base grid: the 720-wide crop is just beyond this device's limit.
        assert_eq!(
            picture(Scale::CroppedBase, [719, 480]),
            Viewport {
                x: 0,
                y: 26,
                width: 640,
                height: 427
            }
        );
        assert_eq!(
            picture(Scale::CroppedBase, [720, 480]),
            Viewport {
                x: -40,
                y: 0,
                width: 720,
                height: 480
            }
        );
        // The same bound must apply to the vertical axis after a quarter turn.
        let turned = Rotation::new(1);
        assert_eq!(
            turned.fit_with_limit(
                (480, 640),
                (240, 160),
                geometry,
                Scale::CroppedBase,
                [480, 719]
            ),
            Some(Viewport {
                x: 26,
                y: 0,
                width: 427,
                height: 640
            })
        );
        let core = Geometry {
            aspect_ratio: Some(1.6),
            ..geometry
        };
        assert_eq!(
            Rotation::default().fit_with_limit(
                (640, 480),
                (240, 160),
                core,
                Scale::Cropped,
                [720, 480]
            ),
            Some(Viewport {
                x: 0,
                y: 40,
                width: 640,
                height: 400
            })
        );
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
