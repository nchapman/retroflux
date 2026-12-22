use super::*;
use retroflux_ui::{GlesRenderer, Rect};
use std::sync::Arc;
use std::time::Instant;

#[test]
#[ignore = "requires a GLES 2 display; measures draw and GPU completion without swap"]
#[allow(unsafe_code)]
fn benchmark_gles_carousel() {
    let screen = crate::display::Screen::new(crate::Device::Brick, false).unwrap();
    let gl = screen.context();
    // SAFETY: Screen owns the current context through renderer drop and both fences.
    let mut renderer = unsafe { GlesRenderer::new(gl.clone()).unwrap() };
    let mut ui = ui::new();
    let viewport = Viewport::new(WIDTH, HEIGHT, 480., 1.).unwrap();
    let cards: Vec<Arc<[u8]>> = (0..6).map(|i| vec![i * 33; 512 * 384 * 4].into()).collect();
    for count in [3, 6] {
        let frames: Vec<_> = (0..24)
            .map(|step| {
                let mut canvas = ui.canvas::<()>(viewport);
                for (i, pixels) in cards[..count].iter().enumerate() {
                    let bounds = Rect {
                        x: i as f32 * 100. - step as f32 * 4.,
                        y: 60.,
                        width: 300.,
                        height: 225.,
                    };
                    canvas.image(bounds, 512, 384, pixels.clone());
                }
                canvas.text(
                    Rect {
                        width: 400.,
                        height: 48.,
                        ..Rect::default()
                    },
                    "Game Boy Color",
                    Default::default(),
                );
                canvas.finish()
            })
            .collect();
        renderer.draw(&mut ui, &frames[0]).unwrap();
        // SAFETY: Same current context as above.
        unsafe { gl.finish() };
        let start = Instant::now();
        for frame in frames.iter().cycle().take(240) {
            renderer.draw(&mut ui, frame).unwrap();
        }
        // SAFETY: Same current context as above.
        unsafe { gl.finish() };
        println!(
            "{count} moving cards, 240 draws: {:?} mean",
            start.elapsed() / 240
        );
    }
}
