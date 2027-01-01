//! Clean system tiles. Controllercons 2.1 by Kieran McClung is distributed
//! under SIL OFL 1.1 (assets/controllercons/LICENSE.txt). As in Menu Studio,
//! use inherited fill for primary paths and currentColor for secondary ones.
//! The remaining SVGs are original Retroflux artwork.

use std::{cell::RefCell, collections::VecDeque, sync::Arc};

use resvg::{tiny_skia, usvg};

use crate::{Canvas, Color, Rect};

macro_rules! artwork {
    ($($name:ident => $path:literal),+ $(,)?) => {
        /// Duotone artwork for a Clean system tile.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum SystemIcon { $($name),+ }

        impl SystemIcon {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name),+];

            fn svg(self) -> &'static str {
                match self {
                    $(Self::$name => include_str!(concat!("assets/", $path, ".svg"))),+
                }
            }
        }
    };
}

artwork! {
    GameBoy => "game-boy",
    GameBoyAdvance => "game-boy-advance",
    GameCube => "controllercons/gamecube",
    N64 => "controllercons/n64",
    Nes => "controllercons/nes",
    Snes => "controllercons/snes",
    Pico8 => "pico-8",
    Dreamcast => "controllercons/dreamcast",
    Genesis => "controllercons/mega-drive",
    Saturn => "controllercons/sega-saturn",
    PlayStation => "controllercons/ps1",
    Atari2600 => "controllercons/atari-2600",
    Jaguar => "controllercons/atari-jaguar",
    MasterSystem => "controllercons/master-system",
    PlayStation2 => "controllercons/ps2",
    PlayStation3 => "controllercons/ps3",
    PlayStation4 => "controllercons/ps4",
    Switch => "controllercons/joy-cons",
    VirtualBoy => "controllercons/virtual-boy",
    Wii => "controllercons/wii",
    WiiU => "controllercons/wii-u",
    Xbox => "controllercons/xbox",
    Xbox360 => "controllercons/xbox-360",
    XboxOne => "controllercons/xbox-one",
    ThreeDo => "3do",
    Keyboard => "keyboard",
    Mouse => "mouse",
    Phone => "phone",
    Arcade => "arcade",
    Keypad => "keypad",
    Handheld => "handheld",
    Joystick => "joystick",
    Famicom => "famicom",
    Pinball => "pinball",
    GameGear => "game-gear",
    GameBoyColor => "game-boy-color",
    ThreeDs => "3ds",
    Ds => "ds",
    NeoGeo => "neo-geo",
    NeoGeoCd => "neo-geo-cd",
    Pocket => "neo-geo-pocket",
    PcEngine => "pc-engine",
    Psp => "psp",
    Vita => "vita",
    WonderSwan => "wonderswan",
    Mini => "mini",
    Remote => "remote",
    TwoButton => "two-button",
    FourButton => "four-button",
    SixButton => "six-button",
    AllGames => "all-games",
    Favorites => "favorites",
    Recent => "recent",
    Collections => "collections",
    Generic => "generic",
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Art {
    icon: SystemIcon,
    accent: Color,
    side: u32,
    em: u32,
}

pub(super) fn draw<M>(
    canvas: &mut Canvas<'_, M>,
    bounds: Rect,
    icon: SystemIcon,
    accent: Color,
    em: f32,
) {
    let fraction = match icon {
        SystemIcon::N64
        | SystemIcon::Dreamcast
        | SystemIcon::Wii
        | SystemIcon::Atari2600
        | SystemIcon::Ds
        | SystemIcon::ThreeDs
        | SystemIcon::Phone
        | SystemIcon::Remote
        | SystemIcon::Mini
        | SystemIcon::Keypad
        | SystemIcon::Mouse
        | SystemIcon::Pinball
        | SystemIcon::GameBoyColor => 0.46,
        SystemIcon::GameCube => 0.54,
        SystemIcon::AllGames => 0.48,
        _ => 0.59,
    };
    let scale = canvas.scale();
    let size = (bounds.width * fraction * scale).round();
    if !size.is_finite() || size < 1. {
        return;
    }
    // Bound both the supersampled raster and the padded Canvas image. Studio
    // caps the label at 15% of a tile and its smallest icon is 46% wide.
    // Nine padded icons (≤376²), two tile surfaces (≤400² and
    // ≤652²), and the backdrop fit the software renderer's 2 Mi-pixel limit.
    let side = (size as u32).min(256);
    let em = (em * scale * (side as f32 / size)).round() as u32;
    let art = Art {
        icon,
        accent,
        side,
        em: em.min(side.div_ceil(3)),
    };
    let width = art.width();
    let extent = (size * width as f32 / side as f32).round();
    let bounds = Rect {
        x: ((bounds.x + bounds.width * 0.5) * scale - extent * 0.5).round() / scale,
        y: ((bounds.y + bounds.height * 0.34) * scale - extent * 0.5).round() / scale,
        width: extent / scale,
        height: extent / scale,
    };
    canvas.image(bounds, width, width, art.pixels());
}

impl Art {
    fn width(self) -> u32 {
        // Leave four sigmas plus the vertical offset on both sides so the
        // silhouette (not the shadow) stays centered in the image.
        self.side + 2 * ((0.68 * self.em as f32).ceil() as u32 + 1)
    }

    fn pixels(self) -> Arc<[u8]> {
        // A page of nine even at the raster cap. Preserve allocation identity
        // for the renderer; evict stale sizes and themes on resize.
        const MAX_BYTES: usize = 12 * 1024 * 1024;
        thread_local! {
            static CACHE: RefCell<VecDeque<(Art, Arc<[u8]>)>> = const { RefCell::new(VecDeque::new()) };
        }
        CACHE.with_borrow_mut(|cache| {
            if let Some(index) = cache.iter().position(|(art, _)| *art == self) {
                let (_, pixels) = cache.remove(index).unwrap();
                cache.push_front((self, pixels.clone()));
                return pixels;
            }
            let pixels = self.rasterize();
            let mut bytes = cache.iter().map(|(_, p)| p.len()).sum::<usize>() + pixels.len();
            while cache.len() >= 48 || bytes > MAX_BYTES {
                bytes -= cache.pop_back().unwrap().1.len();
            }
            cache.push_front((self, pixels.clone()));
            pixels
        })
    }

    fn rasterize(self) -> Arc<[u8]> {
        let [top, bottom, controls] =
            palette(self.accent).map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"));
        let style = format!(
            r#"fill="url(#shell)" color="{controls}">
            <linearGradient id="shell" x1="15%" x2="42%" y2="100%">
              <stop offset="0" stop-color="{top}"/>
              <stop offset="1" stop-color="{bottom}"/>
            </linearGradient>"#
        );
        let svg = self.icon.svg().replace(r#"id="pad">"#, &style);
        let tree = usvg::Tree::from_str(&svg, &Default::default(), &Default::default())
            .expect("valid bundled system artwork");
        // Sample fine controls at twice the output resolution. Average before
        // unpremultiplying so partially covered edges retain their color.
        let side = self.side * 2;
        let mut pixmap = tiny_skia::Pixmap::new(side, side).expect("bounded icon size");
        let scale = side as f32 / tree.size().width();
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let width = self.width() as usize;
        let pad = (width - self.side as usize) / 2;
        let mut pixels = vec![0u8; width * width * 4];
        let mut shadow = vec![0; width * width];
        // Preserve the fractional offset at small handheld label sizes.
        let offset = self.em as usize * 12;
        let shift = offset / 100 * width;
        let fraction = offset % 100;
        let stride = side as usize * 4;
        for (y, rows) in pixmap.data().chunks_exact(2 * stride).enumerate() {
            let (a, b) = rows.split_at(stride);
            for (x, (a, b)) in a
                .as_chunks::<8>()
                .0
                .iter()
                .zip(b.as_chunks::<8>().0)
                .enumerate()
            {
                let i = (y + pad) * width + x + pad;
                for c in 0..4 {
                    let sum = [a[c], a[c + 4], b[c], b[c + 4]]
                        .map(u16::from)
                        .iter()
                        .sum::<u16>();
                    pixels[i * 4 + c] = ((sum + 2) / 4) as u8;
                }
                let alpha = pixels[i * 4 + 3];
                let lower = ((usize::from(alpha) * fraction + 50) / 100) as u8;
                shadow[i + shift] += alpha - lower;
                shadow[i + shift + width] = lower;
            }
        }
        super::blur(&mut shadow, width, 0.14 * self.em as f32);
        // Composite #08112229 behind the premultiplied icon, then return
        // straight RGBA. Don't premultiply the faint shadow into 8-bit RGB.
        for (pixel, mask) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(shadow) {
            let alpha = u32::from(pixel[3]);
            let behind = (u32::from(mask) * 41 * (255 - alpha) + 32512) / 65025;
            let total = alpha + behind;
            if total != 0 && alpha != 255 {
                for (c, shade) in pixel.iter_mut().zip([8, 17, 34]) {
                    *c = ((u32::from(*c) * 255 + shade * behind + total / 2) / total) as u8;
                }
                pixel[3] = total as u8;
            }
        }
        pixels.into()
    }
}

// Studio's relative OKLCH shell and controls, including custom seeds. Only
// chroma and hue survive the lightness override. Use the sRGB ↔ Oklab
// matrices from https://bottosson.github.io/posts/oklab/ on cache misses.
fn palette(Color([r, g, b, _]): Color) -> [[u8; 3]; 3] {
    let [r, g, b] = [r, g, b].map(|v| {
        let x = f32::from(v) / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    let a = 1.9779985 * l - 2.4285922 * m + 0.4505937 * s;
    let b = 0.02590404 * l + 0.78277177 * m - 0.80867577 * s;
    let chroma = a.hypot(b);
    let hue = b.atan2(a);
    let shell = hue + 7f32.to_radians();
    let c = chroma.min(0.085);
    [
        // color-mix(in oklab, var(--shell), white 27%)
        srgb(0.56 * 0.73 + 0.27, c * 0.73, shell),
        srgb(0.56, c, shell),
        srgb(0.95, chroma.min(0.072), hue),
    ]
}

fn srgb(lightness: f32, chroma: f32, hue: f32) -> [u8; 3] {
    let a = chroma * hue.cos();
    let b = chroma * hue.sin();
    let l = (lightness + 0.39633778 * a + 0.21580376 * b).powi(3);
    let m = (lightness - 0.105561346 * a - 0.06385417 * b).powi(3);
    let s = (lightness - 0.08948418 * a - 1.2914855 * b).powi(3);
    [
        4.0767417 * l - 3.3077116 * m + 0.23096994 * s,
        -1.268438 * l + 2.6097574 * m - 0.3413194 * s,
        -0.004196086 * l - 0.7034186 * m + 1.7076147 * s,
    ]
    .map(|v| {
        let x = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (x * 255.).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::MINT;

    #[test]
    fn studio_shell_gradient_and_controls_follow_the_seed() {
        for ([r, g, b], expected) in [
            (
                [105, 238, 209],
                [[107, 165, 156], [43, 133, 122], [187, 255, 237]],
            ),
            (
                [125, 201, 255],
                [[122, 156, 189], [74, 121, 164], [196, 246, 255]],
            ),
            (
                [192, 163, 255],
                [[161, 143, 183], [128, 103, 157], [244, 229, 255]],
            ),
            (
                [255, 152, 197],
                [[185, 136, 150], [157, 95, 114], [255, 219, 243]],
            ),
            (
                [255, 150, 126],
                [[186, 140, 123], [159, 99, 77], [255, 222, 207]],
            ),
            (
                [255, 213, 104],
                [[164, 152, 108], [132, 116, 53], [255, 237, 184]],
            ),
        ] {
            assert_eq!(palette(Color::rgb(r, g, b)), expected);
        }
        for [r, g, b] in palette(Color::rgb(82, 82, 82)) {
            assert_eq!([r, g, b], [r; 3]);
        }
    }

    #[test]
    fn every_pad_renders_controls_and_a_padded_straight_alpha_shadow() {
        for &icon in SystemIcon::ALL {
            let art = Art {
                icon,
                accent: MINT,
                side: 96,
                em: 20,
            };
            let pixels = art.pixels();
            assert!(Arc::ptr_eq(&pixels, &art.pixels()));
            let width = art.width() as usize;
            let texels = pixels.as_chunks::<4>().0;
            assert!(texels.contains(&[187, 255, 237, 255]), "{icon:?}");
            assert!(
                texels.iter().any(|p| matches!(p, [8, 17, 34, 1..=41])),
                "{icon:?}"
            );
            for i in 0..width {
                for edge in [i, texels.len() - 1 - i, i * width, (i + 1) * width - 1] {
                    assert_eq!(texels[edge][3], 0, "{icon:?}");
                }
            }
        }
    }

    #[test]
    fn shadow_follows_the_steps_of_the_pico_pad_not_the_svg_box() {
        let pad = Art {
            icon: SystemIcon::Pico8,
            accent: MINT,
            side: 128,
            em: 24,
        };
        let pixels = pad.pixels();
        let width = pad.width() as usize;
        let inset = (width - 128) / 2;
        let at = |x: usize, y: usize| pixels.as_chunks::<4>().0[(inset + y) * width + inset + x];
        assert!(at(64, 36)[0] > at(64, 76)[0]);
        assert_eq!(at(64, 97)[3], 0);
        assert!(at(20, 97)[3] > at(20, 30)[3]);
        assert_ne!(pixels, Art { em: 22, ..pad }.pixels());
        assert_ne!(
            pixels,
            Art {
                accent: Color::WHITE,
                ..pad
            }
            .pixels()
        );
    }
}
