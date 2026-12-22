//! Menu Studio's Lucide icons and cartridge. See `icons/generate.cjs` and
//! `icons/LUCIDE-LICENSE.txt` for the 64×64 coverage masks.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use crate::{Canvas, Color, Rect};

const SIDE: u32 = 64;

macro_rules! icons {
    ($($name:ident),+ $(,)?) => {
        /// A tintable Clean menu icon.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon { $($name),+ }

        impl Icon {
            fn mask(self) -> &'static [u8; (SIDE * SIDE) as usize] {
                match self {
                    $(Self::$name => include_bytes!(concat!("icons/", stringify!($name), ".a8"))),+
                }
            }
        }
    };
}

icons! {
    Play, Save, Load, Settings, Reset, Quit, Controller, Cartridge, Layers, Folder,
    Heart, Search, Info, Star, Clock, Check, Back, Chevron, Volume, Video, Display,
    Gear, Delete, Sliders, Palette, Keyboard, Disc, Plus, Minus, Power, Battery, BatteryLow,
    BatteryMedium, BatteryFull, Grid,
}

struct Tinted {
    icon: Icon,
    color: Color,
    pixels: Arc<[u8]>,
}

impl Icon {
    pub(super) fn draw<M>(&self, canvas: &mut Canvas<'_, M>, bounds: Rect, color: Color) {
        canvas.image(bounds, SIDE, SIDE, self.pixels(color));
    }

    fn pixels(self, color: Color) -> Arc<[u8]> {
        // Reuse the same allocation for the renderer's image key. Keep at most
        // 512 KiB of tinted pixels per UI thread, independent of accent changes.
        const LIMIT: usize = 32;
        thread_local! {
            static CACHE: RefCell<VecDeque<Tinted>> = const { RefCell::new(VecDeque::new()) };
        }
        CACHE.with_borrow_mut(|cache| {
            if let Some(hit) = cache.iter().find(|t| t.icon == self && t.color == color) {
                return hit.pixels.clone();
            }
            let [r, g, b, a] = color.0;
            let pixels: Arc<[u8]> = self
                .mask()
                .iter()
                .flat_map(|&coverage| {
                    let alpha = (u16::from(coverage) * u16::from(a) + 127) / 255;
                    [r, g, b, alpha as u8]
                })
                .collect();
            if cache.len() == LIMIT {
                cache.pop_front();
            }
            cache.push_back(Tinted {
                icon: self,
                color,
                pixels: pixels.clone(),
            });
            pixels
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_tints_are_released_after_palette_changes() {
        let first = Arc::downgrade(&Icon::Play.pixels(Color::WHITE));
        for r in 0..64 {
            Icon::Play.pixels(Color::rgb(r, 0, 0));
        }
        assert!(first.upgrade().is_none());
    }

    #[test]
    fn tint_preserves_straight_alpha_and_reuses_images() {
        let icon = Icon::Cartridge;
        let white = icon.pixels(Color::WHITE);
        let muted = icon.pixels(Color([23, 22, 40, 128]));
        assert!(Arc::ptr_eq(&white, &icon.pixels(Color::WHITE)));
        assert_ne!(white, Icon::Controller.pixels(Color::WHITE));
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
