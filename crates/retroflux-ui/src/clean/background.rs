//! Small normalized textures, stretched once by the ordinary image primitive.
//! No readback, blur, or per-selection gradient computation.
use super::{Canvas, Color, Rect, Style};
use std::{
    cell::RefCell,
    sync::{Arc, OnceLock},
};

const W: u32 = 192;
const H: u32 = 144;

pub(super) fn paint<M>(canvas: &mut Canvas<'_, M>, bounds: Rect, style: Style, accent: Color) {
    static SHADE: OnceLock<Arc<[u8]>> = OnceLock::new();
    thread_local! {
        static STOCK:RefCell<Option<(Color,Arc<[u8]>)>>=const {RefCell::new(None)};
    }
    let pixels = if style == Style::Pause {
        SHADE.get_or_init(|| texture(shade)).clone()
    } else {
        STOCK.with_borrow_mut(|cache| {
            if let Some((color, pixels)) = cache
                && *color == accent
            {
                return pixels.clone();
            }
            let pixels = stock(accent);
            *cache = Some((accent, pixels.clone()));
            pixels
        })
    };
    canvas.image(bounds, W, H, pixels);
}

fn texture(sample: impl Fn(f32, f32) -> [u8; 4]) -> Arc<[u8]> {
    let mut pixels = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            pixels.extend(sample(
                (x as f32 + 0.5) / W as f32,
                (y as f32 + 0.5) / H as f32,
            ));
        }
    }
    pixels.into()
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0., 1.)
}

fn shade(x: f32, y: f32) -> [u8; 4] {
    let horizontal = if x < 0.28 {
        mix(247., 209., x / 0.28)
    } else if x < 0.56 {
        mix(209., 68., (x - 0.28) / 0.28)
    } else {
        mix(68., 0., (x - 0.56) / 0.23)
    };
    let vertical = mix(119., 0., y / 0.26) + mix(0., 190., (y - 0.69) / 0.31);
    [
        14,
        16,
        39,
        (horizontal + vertical * (1. - horizontal / 255.)).round() as u8,
    ]
}

// Tint the two dark pools independently of the accent's brightness. A
// nearly neutral accent produces a nearly neutral surface.
fn stock(Color([r, g, b, _]): Color) -> Arc<[u8]> {
    // sRGB endpoints of preview.css's two relative OKLCH stops for each
    // Studio accent. Keep arbitrary caller colors usable without a color engine.
    let (top, bottom) = match [r, g, b] {
        [105, 238, 209] => ([23., 76., 70.], [14., 43., 47.]),
        [125, 201, 255] => ([42., 69., 95.], [32., 38., 56.]),
        [192, 163, 255] => ([74., 58., 90.], [48., 32., 47.]),
        [255, 152, 197] => ([91., 53., 65.], [54., 32., 30.]),
        [255, 150, 126] => ([92., 56., 42.], [51., 35., 20.]),
        [255, 213, 104] => ([75., 66., 29.], [37., 41., 21.]),
        _ => {
            let rgb = [r, g, b].map(f32::from);
            let mean = rgb.iter().sum::<f32>() / 3.;
            let chroma = rgb.map(|v| v - mean);
            (
                std::array::from_fn(|i| [37., 49., 51.][i] + chroma[i] * 0.30),
                std::array::from_fn(|i| [28., 32., 41.][i] + chroma[i] * 0.18),
            )
        }
    };
    texture(|x, y| {
        let a = 1. - ((x - 0.96) / 0.84).hypot(y / 0.92) / 0.95;
        let b = 1. - (x / 0.72).hypot((y - 1.) / 0.70) / 0.92;
        let t = (0.48 * x + 0.52 * y) / 0.84;
        let mut pixel = [255; 4];
        for i in 0..3 {
            let base = mix([25., 27., 35.][i], [16., 16., 23.][i], t);
            pixel[i] = mix(mix(base, bottom[i], b), top[i], a).round() as u8;
        }
        pixel
    })
}
