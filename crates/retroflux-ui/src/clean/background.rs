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
    canvas.gradient(bounds, W, H, pixels);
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
    // Match the Clean .shade stops in Menu Studio's preview.css.
    let horizontal = if x < 0.38 {
        mix(252., 240., x / 0.38)
    } else if x < 0.58 {
        mix(240., 170., (x - 0.38) / 0.20)
    } else {
        mix(170., 0., (x - 0.58) / 0.32)
    };
    let vertical = mix(204., 0., y / 0.34) + mix(0., 245., (y - 0.66) / 0.34);
    // Only vary opacity so the shade never tints the paused game.
    let alpha = horizontal + vertical * (1. - horizontal / 255.);
    [0, 0, 0, alpha.round() as u8]
}

#[cfg(test)]
#[test]
fn pause_dims_gameplay_with_black_and_leaves_the_right_side_clear() {
    let mut ui = crate::clean::ui();
    let view = crate::Viewport::new(640, 480, 480., 1.).unwrap();
    let frame = crate::clean::Screen::<()>::new(&mut ui, view, Style::Pause).finish();
    let [crate::Primitive::Image { image, .. }] = frame.paint.as_slice() else {
        panic!("expected a pause gradient over gameplay");
    };
    let (w, h) = (image.width, image.height);
    for &[r, g, b, _] in image.pixels.as_chunks::<4>().0 {
        assert_eq!([r, g, b], [0; 3]);
    }
    let alpha = |x, y| image.pixels[((y * w + x) * 4 + 3) as usize];
    // Keep busy game art dark behind the action labels, long titles and
    // footer hints, while leaving the far right clear at mid-height.
    assert!(alpha(w * 38 / 100, h / 2) >= 235);
    assert!(alpha(w * 60 / 100, h * 16 / 100) >= 195);
    assert!(alpha(w * 9 / 10, h * 93 / 100) >= 180);
    assert!(alpha(w * 4 / 5, h / 2) >= 40);
    assert_eq!(alpha(w * 92 / 100, h / 2), 0);
}

#[cfg(all(test, feature = "software"))]
#[test]
fn rgb565_preserves_the_local_average_of_dark_gradients() {
    use crate::clean::{MINT, Screen, ui};
    let mut ui = ui();
    // Four output pixels per texel in each direction.
    let view = crate::Viewport::new(W * 4, H * 4, 480., 1.).unwrap();
    for (style, texture) in [
        (Style::Library, stock(MINT)),
        (Style::Pause, texture(shade)),
    ] {
        let frame = Screen::<()>::new(&mut ui, view, style).finish();
        let stride = (W * 4) as usize;
        let mut pixels = vec![0; stride * (H * 4) as usize];
        crate::SoftwareRenderer::default()
            .draw(&mut ui, &frame, &mut pixels, stride)
            .unwrap();
        for (i, src) in texture.as_chunks::<4>().0.iter().enumerate() {
            let start = (i / W as usize * stride + i % W as usize) * 4;
            for (shift, max, reference) in [(11, 31, src[0]), (5, 63, src[1]), (0, 31, src[2])] {
                let mut sum = 0u16;
                for y in 0..4 {
                    for x in 0..4 {
                        sum += (pixels[start + y * stride + x] >> shift) & max;
                    }
                }
                let average = f32::from(sum) * 255. / (16. * f32::from(max));
                let reference = f32::from(reference) * f32::from(src[3]) / 255.;
                assert!(
                    (average - reference).abs() < 0.6,
                    "{average} vs {reference}"
                );
            }
        }
    }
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
