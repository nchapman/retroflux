use super::SoftwareRenderer;
use crate::{Color, Primitive, Rect, Viewport, column, image, text};

#[test]
fn validates_the_last_active_pixel_before_writing() {
    let mut ui = crate::tests::ui();
    let frame = ui.layout(
        Viewport::new(3, 3, 3.0, 1.0).unwrap(),
        column::<()>([]).background(Color::WHITE),
    );
    let mut renderer = SoftwareRenderer::default();
    let mut pixels = [0; 11];
    for stride in [0, 2, 5, usize::MAX / 2, usize::MAX] {
        assert!(renderer.draw(&mut ui, &frame, &mut pixels, stride).is_err());
        assert_eq!(pixels, [0; 11]);
    }
    renderer.draw(&mut ui, &frame, &mut pixels, 4).unwrap();
    assert_eq!(
        pixels,
        [
            65535, 65535, 65535, 0, 65535, 65535, 65535, 0, 65535, 65535, 65535
        ]
    );
}

#[test]
fn clipping_preserves_thumbnail_coordinates_and_blends_over_existing_pixels() {
    let mut ui = crate::tests::ui();
    let rgba = [
        0, 255, 0, 255, 0, 0, 255, 128, 0, 0, 0, 0, 255, 255, 255, 255,
    ];
    let mut frame = ui.layout(
        Viewport::new(6, 4, 4.0, 1.0).unwrap(),
        image::<()>(2, 2, rgba.into()),
    );
    let Primitive::Image { clip, .. } = &mut frame.paint[0] else {
        panic!()
    };
    clip.x = 2.0;
    clip.width = 3.0;
    let red = 0xf800;
    let mut pixels = [red; 24];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 6)
        .unwrap();
    let top = [red, red, 0x07e0, 0x7810, 0x7810, red];
    let bottom = [red, red, red, 0xffff, 0xffff, red];
    assert_eq!(pixels.as_chunks::<6>().0, [top, top, bottom, bottom]);

    let overlay = SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
    let clear = [0; 4];
    let blue = [0, 0, 128, 128];
    let top = [clear, clear, [0, 255, 0, 255], blue, blue, clear];
    let bottom = [clear, clear, clear, [255; 4], [255; 4], clear];
    assert_eq!(
        overlay,
        [top, top, bottom, bottom].as_flattened().as_flattened()
    );
}

#[test]
fn rounded_coverage_is_limited_by_fractional_clip_area() {
    let mut ui = crate::tests::ui();
    let mut frame = ui.layout(
        Viewport::new(4, 4, 4.0, 1.0).unwrap(),
        column::<()>([]).background(Color::WHITE).pill(),
    );
    let Primitive::Rect { clip, .. } = &mut frame.paint[0] else {
        panic!()
    };
    *clip = Rect {
        x: 0.5,
        y: 0.5,
        width: 3.5,
        height: 3.5,
    };
    let mut pixels = [0; 16];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 4)
        .unwrap();
    // Top left is 25% covered by the clip; the opposite corner has only
    // the rounded box's 2.5 - sqrt(4.5) coverage.
    assert_eq!(pixels[0], 0x4208);
    assert_eq!(pixels[1], 0x8410);
    assert_eq!(pixels[5], 0xffff);
    assert_eq!(pixels[15], 0x630c);

    let overlay = SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
    let (rgba, _) = overlay.as_chunks::<4>();
    assert_eq!(rgba[0], [64; 4]);
    assert_eq!(rgba[1], [128; 4]);
    assert_eq!(rgba[5], [255; 4]);
    assert_eq!(rgba[15], [97; 4]);
}

#[test]
fn glyph_masks_tint_ink_and_repeated_draws_are_deterministic() {
    let mut ui = crate::tests::ui();
    let frame = ui.layout(
        Viewport::new(64, 32, 32.0, 1.0).unwrap(),
        text::<()>("AA", 24.0).color(Color::rgb(0, 255, 0)),
    );
    let mut renderer = SoftwareRenderer::default();
    let mut render = || {
        let mut pixels = [0; 64 * 32];
        renderer.draw(&mut ui, &frame, &mut pixels, 64).unwrap();
        pixels
    };
    let pixels = render();
    assert_eq!(pixels, render());
    assert!(pixels.iter().all(|p| p & !0x07e0 == 0));
    assert!(pixels.contains(&0x07e0));
    assert!(pixels.iter().any(|&p| p > 0 && p < 0x07e0));

    let overlay = renderer.draw_overlay(&mut ui, &frame).unwrap();
    assert_eq!(overlay.len(), pixels.len() * 4);
    for (&[r, g, b, a], pixel) in overlay.as_chunks::<4>().0.iter().zip(pixels) {
        assert_eq!([r, g, b], [0, a, 0]);
        assert_eq!(pixel, ((u16::from(a) * 63 + 127) / 255) << 5);
    }
}

#[test]
fn atlas_budget_failure_does_not_partially_draw() {
    let mut ui = crate::tests::ui();
    let rgba: std::sync::Arc<[u8]> = vec![255; 512 * 512 * 4].into();
    let thumbnail = || image::<()>(512, 512, rgba.clone()).width(1.0).height(1.0);
    let frame = ui.layout(
        Viewport::new(1, 9, 9.0, 1.0).unwrap(),
        column((0..9).map(|_| thumbnail())),
    );
    let mut pixels = [0; 9];
    let mut renderer = SoftwareRenderer::default();
    assert!(renderer.draw(&mut ui, &frame, &mut pixels, 1).is_err());
    assert_eq!(pixels, [0; 9]);
    assert!(renderer.draw_overlay(&mut ui, &frame).is_err());
    let frame = ui.layout(
        Viewport::new(1, 8, 8.0, 1.0).unwrap(),
        column((0..8).map(|_| thumbnail())),
    );
    renderer.draw(&mut ui, &frame, &mut pixels, 1).unwrap();
    assert_eq!(&pixels[..8], &[0xffff; 8]);
    assert_eq!(pixels[8], 0);
}

#[test]
fn overlay_blends_in_paint_order_at_physical_resolution() {
    let mut ui = crate::tests::ui();
    let frame = ui.layout(
        Viewport::new(6, 4, 2.0, 1.0).unwrap(),
        column([column::<()>([])
            .height(1.0)
            .background(Color([0, 64, 255, 128]))])
        .background(Color([255, 0, 0, 128])),
    );
    let overlay = SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
    let mut expected = [64, 32, 128, 192].repeat(12);
    expected.extend([128, 0, 0, 128].repeat(12));
    assert_eq!(overlay, expected);
}

#[test]
fn overlay_rejects_excessive_and_overflowing_sizes() {
    let mut ui = crate::tests::ui();
    for (width, height) in [(8192, 8193), (u32::MAX, u32::MAX)] {
        let frame = ui.layout(
            Viewport::new(width, height, 1.0, 1.0).unwrap(),
            column::<()>([]),
        );
        assert!(
            SoftwareRenderer::default()
                .draw_overlay(&mut ui, &frame)
                .is_err()
        );
    }
}
