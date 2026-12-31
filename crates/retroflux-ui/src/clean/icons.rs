//! Menu Studio's Lucide icons and cartridge. See `icons/generate.cjs` and
//! `icons/LUCIDE-LICENSE.txt` for the bundled SVG outlines.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use resvg::{tiny_skia, usvg};

use crate::{Canvas, Color, Rect};

// Covers Clean at 4K with zoom. Limit memory even for extreme viewports.
const MAX_SIDE: u32 = 192;

macro_rules! icons {
    ($($name:ident),+ $(,)?) => {
        /// A tintable Clean menu icon.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon { $($name),+ }

        impl Icon {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name),+];

            fn svg(self) -> &'static str {
                match self {
                    $(Self::$name => include_str!(concat!("icons/", stringify!($name), ".svg"))),+
                }
            }
        }
    };
}

icons! {
    Play, Save, Load, Settings, Reset, Quit, Controller, Cartridge, Layers, Folder,
    Heart, HeartFilled, Search, Info, Star, Clock, Check, Back, Chevron, Volume, Video, Display,
    Gear, Delete, Sliders, Palette, Keyboard, Disc, Plus, Minus, Power, Battery, BatteryLow,
    BatteryMedium, BatteryFull, Grid,
}

struct Tinted {
    icon: Icon,
    color: Color,
    side: u32,
    pixels: Arc<[u8]>,
}

impl Icon {
    pub(super) fn draw<M>(&self, canvas: &mut Canvas<'_, M>, bounds: Rect, color: Color) {
        // Round the size once, rather than snapping opposite edges independently.
        // Identical icons stay square and use the same mask on every row.
        let scale = canvas.scale();
        let size = (bounds.width.min(bounds.height) * scale).round();
        if !size.is_finite() || size < 1. {
            return;
        }
        let side = (size as u32).min(MAX_SIDE);
        let bounds = Rect {
            x: (bounds.x * scale + (bounds.width * scale - size) * 0.5).round() / scale,
            y: (bounds.y * scale + (bounds.height * scale - size) * 0.5).round() / scale,
            width: size / scale,
            height: size / scale,
        };
        canvas.image(bounds, side, side, self.pixels(color, side));
    }

    fn pixels(self, color: Color, side: u32) -> Arc<[u8]> {
        // Reuse the same allocation for the renderer's image key across frames.
        // Keep active tints near the front. Bound both lookup work for small
        // icons and retained pixel memory on high-resolution displays.
        const LIMIT: usize = 96;
        const MAX_BYTES: usize = 4 * 1024 * 1024;
        thread_local! {
            static CACHE: RefCell<VecDeque<Tinted>> = const { RefCell::new(VecDeque::new()) };
        }
        CACHE.with_borrow_mut(|cache| {
            if let Some(index) = cache
                .iter()
                .position(|t| t.icon == self && t.color == color && t.side == side)
            {
                let hit = cache.remove(index).unwrap();
                let pixels = hit.pixels.clone();
                cache.push_front(hit);
                return pixels;
            }
            let pixels = self.rasterize(color, side);
            let mut bytes = cache.iter().map(|t| t.pixels.len()).sum::<usize>() + pixels.len();
            while cache.len() >= LIMIT || bytes > MAX_BYTES {
                bytes -= cache.pop_back().unwrap().pixels.len();
            }
            cache.push_front(Tinted {
                icon: self,
                color,
                side,
                pixels: pixels.clone(),
            });
            pixels
        })
    }

    fn rasterize(self, Color([r, g, b, a]): Color, side: u32) -> Arc<[u8]> {
        let tree = usvg::Tree::from_str(self.svg(), &Default::default(), &Default::default())
            .expect("valid bundled Clean icon");
        // A single antialiasing sample grid can still give parallel strokes
        // different weights at small sizes. Average a 2x2 grid per output pixel.
        let width = side * 2;
        let scale = width as f32 / tree.size().width();
        let mut pixmap = tiny_skia::Pixmap::new(width, width).expect("bounded icon size");
        let mut transform = tiny_skia::Transform::from_scale(scale, scale);
        if matches!(
            self,
            Self::Battery | Self::BatteryLow | Self::BatteryMedium | Self::BatteryFull
        ) {
            // The terminal shifts the body's symmetry axis to x=10, not 12.
            // Snap that axis to a half pixel so both gaps mirror one another.
            let center = 10. * scale;
            transform = transform.post_translate(center.round() - center, 0.);
        }
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        // Only the coverage is needed. The UI expects straight, not premultiplied, RGBA.
        let mut pixels = Vec::with_capacity((side * side * 4) as usize);
        for rows in pixmap.pixels().chunks_exact(width as usize * 2) {
            let (top, bottom) = rows.split_at(width as usize);
            for (upper, lower) in top.as_chunks::<2>().0.iter().zip(bottom.as_chunks::<2>().0) {
                let sum: u16 = upper
                    .iter()
                    .chain(lower)
                    .map(|p| u16::from(p.alpha()))
                    .sum();
                let coverage = (sum + 2) / 4;
                let alpha = (coverage * u16::from(a) + 127) / 255;
                pixels.extend([r, g, b, alpha as u8]);
            }
        }
        pixels.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_unrenderable_icon_sizes() {
        let mut ui = crate::clean::ui();
        let mut canvas = ui.canvas::<()>(crate::Viewport::new(64, 64, 64., 1.).unwrap());
        for size in [0.1, f32::NAN, f32::INFINITY] {
            Icon::Heart.draw(
                &mut canvas,
                Rect {
                    width: size,
                    height: size,
                    ..Rect::default()
                },
                Color::WHITE,
            );
        }
        assert!(canvas.finish().paint.is_empty());
    }

    #[test]
    fn frequently_drawn_icons_survive_palette_changes() {
        let hot = Icon::Heart.pixels(Color::WHITE, 24);
        for r in 0..160 {
            Icon::Play.pixels(Color::rgb(r, 0, 0), 24);
            assert!(Arc::ptr_eq(&hot, &Icon::Heart.pixels(Color::WHITE, 24)));
        }
    }

    #[test]
    fn battery_bars_keep_equal_ink_at_handheld_and_desktop_sizes() {
        let mut ui = crate::clean::ui();
        for side in 10..=96 {
            let view = crate::Viewport::new(side, side, 24., 1.).unwrap();
            let n = side as usize;
            let mut row = |icon: Icon| {
                let mut canvas = ui.canvas::<()>(view);
                icon.draw(
                    &mut canvas,
                    Rect {
                        width: 24.,
                        height: 24.,
                        ..Rect::default()
                    },
                    Color::WHITE,
                );
                let frame = canvas.finish();
                let [crate::Primitive::Image { image, .. }] = frame.paint.as_slice() else {
                    panic!("expected a single battery icon");
                };
                assert_eq!((image.width, image.height), (side, side));
                image.pixels.as_chunks::<4>().0[n / 2 * n..][..n]
                    .iter()
                    .map(|p| u16::from(p[3]))
                    .collect::<Vec<_>>()
            };

            // The 24-unit drawing has equal strokes centered at 6, 10 and 14.
            // Integrate antialiased ink, not the number of fully lit pixels.
            let edge = |x: usize| (x * n + 12) / 24;
            // At 10px the outline can touch the last bar's measurement window.
            let full = row(Icon::BatteryFull);
            let empty = row(Icon::Battery);
            let ink = [4, 8, 12].map(|x| {
                (edge(x)..edge(x + 4))
                    .map(|i| full[i] - empty[i])
                    .sum::<u16>()
            });
            let spread = ink.iter().max().unwrap() - ink.iter().min().unwrap();
            assert!(spread <= 40, "{side}px: {ink:?}");

            // Equal ink isn't enough if the spaces appear uneven. At 21px
            // the battery body centers on the boundary between pixels 8 and 9.
            if side == 21 {
                for x in 4..9 {
                    assert!(full[x].abs_diff(full[17 - x]) <= 16, "{full:?}");
                }
            }
        }
    }

    #[test]
    fn all_bundled_icons_render_at_the_requested_size() {
        for &icon in Icon::ALL {
            for side in [12, 24, 96] {
                let pixels = icon.pixels(Color::WHITE, side);
                assert_eq!(pixels.len(), (4 * side * side) as usize);
                let texels = pixels.as_chunks::<4>().0;
                assert!(texels.iter().any(|p| p[3] == 0), "{icon:?}");
                assert!(texels.iter().any(|p| p[3] > 0), "{icon:?}");
            }
        }
    }

    #[test]
    fn old_tints_are_released_after_palette_changes() {
        let first = Arc::downgrade(&Icon::Play.pixels(Color::WHITE, 24));
        for r in 0..160 {
            Icon::Play.pixels(Color::rgb(r, 0, 0), 24);
        }
        assert!(first.upgrade().is_none());
    }

    #[test]
    fn tint_preserves_straight_alpha_and_reuses_images() {
        let icon = Icon::Cartridge;
        let white = icon.pixels(Color::WHITE, 24);
        let muted = icon.pixels(Color([23, 22, 40, 128]), 24);
        assert!(Arc::ptr_eq(&white, &icon.pixels(Color::WHITE, 24)));
        assert_ne!(white, Icon::Controller.pixels(Color::WHITE, 24));
        assert!(muted.as_chunks::<4>().0.iter().any(|p| p[3] == 128));
        assert!(
            muted
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| (1..128).contains(&p[3]))
        );
        for (src, dst) in white
            .as_chunks::<4>()
            .0
            .iter()
            .zip(muted.as_chunks::<4>().0.iter())
        {
            assert_eq!(*dst, [23, 22, 40, src[3].div_ceil(2)]);
        }
    }
}
