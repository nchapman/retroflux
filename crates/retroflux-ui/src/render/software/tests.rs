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
fn image_budget_failure_does_not_partially_draw() {
    let mut ui = crate::tests::ui();
    let thumbnail = || {
        image::<()>(512, 512, vec![255; 512 * 512 * 4].into())
            .width(1.0)
            .height(1.0)
    };
    let frame = ui.layout(
        Viewport::new(1, 9, 9.0, 1.0).unwrap(),
        column((0..9).map(|_| thumbnail())),
    );
    let mut pixels = [0; 9];
    let mut renderer = SoftwareRenderer::default();
    assert_eq!(
        renderer.draw(&mut ui, &frame, &mut pixels, 1).unwrap_err(),
        "UI exceeds software image budget"
    );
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
fn direct_blits_match_packed_sampling_in_paint_order() {
    use super::prepare;
    use cosmic_text::SwashCache;
    let mut ui = crate::tests::ui();
    let viewport = Viewport::new(31, 19, 19., 1.).unwrap();
    let rgba: std::sync::Arc<[u8]> = (0..16 * 16)
        .flat_map(|i| {
            [
                i as u8,
                (3 * i) as u8,
                (7 * i) as u8,
                [0, 1, 123, 254, 255][i % 5],
            ]
        })
        .collect();
    for (width, height) in [(16., 16.), (7., 8.), (34., 29.), (32., 16.)] {
        let mut canvas = ui.canvas::<()>(viewport);
        let bounds = Rect {
            x: -2.,
            y: -1.,
            width,
            height,
        };
        canvas.image(bounds, 16, 16, rgba.clone());
        canvas.fill(bounds, Color::rgb(19, 40, 55), 3.);
        canvas.image(
            Rect {
                x: 1.,
                y: 2.,
                ..bounds
            },
            1,
            1,
            [21, 67, 159, 97].into(),
        );
        canvas.image(bounds, 16, 16, rgba.clone());
        let mut frame = canvas.finish();
        for fractional in [false, true] {
            if fractional {
                let Primitive::Image { clip, .. } = frame.paint.last_mut().unwrap() else {
                    panic!()
                };
                clip.x += 0.25;
                clip.height -= 0.5;
            }
            let packed = prepare(&mut SwashCache::new(), &mut ui, &frame, Some(2), true).unwrap();
            let mut expected = [0x8b54; 33 * 19 - 2];
            let mut actual = expected;
            let mut edges = Vec::new();
            let mut surface =
                super::Surface::new(&mut expected, 33, packed.viewport, 0., &mut edges);
            for (atlas, range) in packed.batches {
                for quad in &packed.quads[range] {
                    super::draw_quad(&mut surface, quad, &atlas.pixels, super::SIDE as usize);
                }
            }
            SoftwareRenderer::default()
                .draw(&mut ui, &frame, &mut actual, 33)
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn shared_images_count_once_and_do_not_consume_glyph_pages() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(32, 32, 32., 1.).unwrap());
    let bounds = Rect {
        width: 32.,
        height: 32.,
        ..Rect::default()
    };
    for _ in 0..8 {
        let pixels: std::sync::Arc<[u8]> = vec![255; 512 * 512 * 4].into();
        canvas.image(bounds, 512, 512, pixels.clone());
        canvas.image(bounds, 512, 512, pixels);
    }
    canvas.text(
        bounds,
        "A",
        crate::TextStyle {
            color: Color::BLACK,
            ..Default::default()
        },
    );
    let mut pixels = [0; 32 * 32];
    let frame = canvas.finish();
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 32)
        .unwrap();
    assert!(pixels.contains(&0xffff));
    assert!(pixels.iter().any(|&p| p != 0xffff));
}

#[test]
fn rotation_about_external_pivot_moves_offscreen_art_into_translated_clip() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(7, 5, 5., 1.).unwrap());
    // Clockwise about (0, 2) moves the top left to (4, 2), with the
    // source rows running from right to left. Clip off the bottom row.
    canvas.set_clip(Some(Rect {
        x: 0.,
        y: 0.,
        width: 7.,
        height: 3.,
    }));
    canvas.transformed_image(
        Rect {
            x: 0.,
            y: -2.,
            width: 2.,
            height: 2.,
        },
        2,
        2,
        [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ]
        .into(),
        crate::ImageTransform {
            degrees: 90.,
            origin: [0., 2.],
            ..Default::default()
        },
    );
    let mut frame = canvas.finish();
    frame.translate(1., -1.);
    let mut pixels = [0; 8 * 5];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 8)
        .unwrap();
    let mut expected = [0; 8 * 5];
    expected[11..13].copy_from_slice(&[0x001f, 0xf800]);
    assert_eq!(pixels, expected);
}

#[test]
fn reflection_flips_texels_not_the_clipped_alpha_ramp() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(4, 5, 5., 1.).unwrap());
    canvas.set_clip(Some(Rect {
        x: 1.,
        y: 1.,
        width: 2.,
        height: 3.,
    }));
    canvas.transformed_image(
        Rect {
            x: 0.,
            y: 0.,
            width: 4.,
            height: 4.,
        },
        1,
        2,
        [255, 0, 0, 128, 0, 255, 0, 255].into(),
        crate::ImageTransform {
            flip_y: true,
            opacity: [1., 0.],
            ..Default::default()
        },
    );
    let mut pixels = [0; 4 * 5];
    let frame = canvas.finish();
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 4)
        .unwrap();
    // Pixel centers at 3/8, 5/8 and 7/8; red already has half opacity.
    assert_eq!(
        pixels.as_chunks::<4>().0,
        [
            [0; 4],
            [0, 39 << 5, 39 << 5, 0],
            [0, 6 << 11, 6 << 11, 0],
            [0, 2 << 11, 2 << 11, 0],
            [0; 4],
        ]
    );
    let overlay = SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
    let rgba = overlay.as_chunks::<4>().0;
    assert_eq!(rgba[5], [0, 159, 0, 159]);
    assert_eq!(rgba[9], [48, 0, 0, 48]);
    assert_eq!(rgba[13], [16, 0, 0, 16]);
}

#[test]
fn gradient_dithering_is_only_for_rgb565() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(4, 4, 4., 1.).unwrap());
    let bounds = Rect {
        width: 4.,
        height: 4.,
        ..Rect::default()
    };
    let color = [128, 128, 128, 255];
    canvas.gradient(bounds, 2, 1, color.repeat(2).into());
    let frame = canvas.finish();
    let mut renderer = SoftwareRenderer::default();
    let mut pixels = [0; 16];
    renderer.draw(&mut ui, &frame, &mut pixels, 4).unwrap();
    assert!(pixels.iter().any(|&pixel| pixel != pixels[0]));
    assert_eq!(
        renderer.draw_overlay(&mut ui, &frame).unwrap(),
        color.repeat(16)
    );
}

#[test]
fn single_texel_rotation_leaves_bounding_box_corners_untouched() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(7, 7, 7., 1.).unwrap());
    canvas.transformed_image(
        Rect {
            x: 2.,
            y: 2.,
            width: 3.,
            height: 3.,
        },
        1,
        1,
        [255; 4].into(),
        crate::ImageTransform {
            degrees: -45.,
            ..Default::default()
        },
    );
    let frame = canvas.finish();
    let mut pixels = [0; 49];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 7)
        .unwrap();
    for (i, pixel) in pixels.into_iter().enumerate() {
        let distance = (i % 7).abs_diff(3) + (i / 7).abs_diff(3);
        assert_eq!(pixel, if distance <= 2 { 0xffff } else { 0 }, "pixel {i}");
    }
}

#[test]
fn aperture_preserves_gameplay_and_does_not_shift_split_image_spans() {
    let mut ui = crate::tests::ui();
    let mut renderer = SoftwareRenderer::default();
    let artwork: std::sync::Arc<[u8]> = (0..17 * 11)
        .flat_map(|i| [i as u8, (i * 7) as u8, (i * 13) as u8, 150])
        .collect();
    for (width, height) in [(17, 11), (16, 10)] {
        let viewport = Viewport::new(width, height, height as f32, 1.).unwrap();
        let mut canvas = ui.canvas::<()>(viewport);
        let bounds = Rect {
            width: 17.,
            height: 11.,
            ..Rect::default()
        };
        canvas.fill(bounds, Color::WHITE, 0.);
        canvas.image(bounds, 17, 11, artwork.clone());
        for degrees in [0., 12.] {
            canvas.transformed_image(
                Rect {
                    x: -2.,
                    y: -1.,
                    width: 22.,
                    height: 15.,
                },
                17,
                11,
                artwork.clone(),
                crate::ImageTransform {
                    degrees,
                    flip_y: true,
                    opacity: [0.8, 0.2],
                    ..Default::default()
                },
            );
        }
        let mut frame = canvas.finish();
        let stride = 19;
        let game: Vec<_> = (0..stride * height as usize)
            .map(|i| 0xb000 + i as u16)
            .collect();
        let mut unmasked = game.clone();
        renderer
            .draw(&mut ui, &frame, &mut unmasked, stride)
            .unwrap();
        let overlay = renderer.draw_overlay(&mut ui, &frame).unwrap();
        for radius in [0.25, 3., 5.75, 8.5, 20., 0.] {
            frame.aperture = radius;
            let mut actual = game.clone();
            renderer.draw(&mut ui, &frame, &mut actual, stride).unwrap();
            let masked = renderer.draw_overlay(&mut ui, &frame).unwrap();
            for (i, &pixel) in actual.iter().enumerate() {
                let x = i % stride;
                let y = i / stride;
                let dx = x as f32 + 0.5 - width as f32 * 0.5;
                let dy = y as f32 + 0.5 - height as f32 * 0.5;
                let untouched = x >= width as usize || dx * dx + dy * dy < radius * radius;
                if x < width as usize {
                    let start = (y * width as usize + x) * 4;
                    assert_eq!(
                        &masked[start..start + 4],
                        if untouched {
                            &[0; 4]
                        } else {
                            &overlay[start..start + 4]
                        }
                    );
                }
                assert_eq!(
                    pixel,
                    if untouched { game[i] } else { unmasked[i] },
                    "({x}, {y}) at {radius}"
                );
            }
        }
    }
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

// Keep the original pixel math, but never offer the packed surface view.
#[derive(Clone, Copy, Default)]
struct Scalar(u16);

impl super::Pixel for Scalar {
    fn blend(self, color: [u8; 4]) -> Self {
        Self(self.0.blend(color))
    }

    fn dithered(self, color: [u8; 4], bias: u16) -> Self {
        Self(self.0.dithered(color, bias))
    }
}

#[track_caller]
fn compare_scalar(ui: &mut crate::Ui, primitive: Primitive) {
    let viewport = Viewport::new(79, 37, 37., 1.).unwrap();
    let mut frame = ui.canvas::<()>(viewport).finish();
    frame.paint.push(primitive);
    let mut renderer = SoftwareRenderer::default();
    for aperture in [0., 13.75] {
        frame.aperture = aperture;
        let stride = 83;
        let mut actual: Vec<_> = (0..stride * 37 - 4).map(|i| (i * 40503) as u16).collect();
        let mut expected: Vec<_> = actual.iter().copied().map(Scalar).collect();
        let prepared = renderer.prepare(ui, &frame).unwrap();
        renderer.rasterize(prepared, &mut expected, stride, aperture);
        renderer.draw(ui, &frame, &mut actual, stride).unwrap();
        for (i, (pixel, reference)) in actual.into_iter().zip(expected).enumerate() {
            assert_eq!(
                pixel,
                reference.0,
                "({}, {}) aperture {aperture}",
                i % stride,
                i / stride
            );
        }
    }
}

#[test]
fn large_solid_interiors_and_antialiased_edges_match_scalar_coverage() {
    let mut ui = crate::tests::ui();
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let full = rect(0., 0., 79., 37.);
    for (bounds, clip) in [
        (full, full),
        (rect(1.25, 2.625, 75.5, 31.75), full),
        (rect(-3.75, -1.25, 78., 37.), rect(2.25, 1.5, 71.625, 32.25)),
        (rect(-9., -3., 93., 41.), rect(3., 2., 65., 33.)),
        (rect(2., 1., 34., 34.), full),
        (rect(-16_777_216., 1., 16_777_284., 32.), full),
    ] {
        for radius in [0., 0.375, 7.125, 100.] {
            for alpha in [1, 93, 254, 255] {
                compare_scalar(
                    &mut ui,
                    Primitive::Rect {
                        bounds,
                        clip,
                        radius,
                        color: Color([37, 131, 241, alpha]),
                    },
                );
            }
        }
    }
}

#[test]
fn scaled_gradients_match_scalar_dithering_at_split_spans_and_tails() {
    let mut ui = crate::tests::ui();
    let bounds = Rect {
        x: -5.,
        y: -2.,
        width: 87.,
        height: 42.,
    };
    let opaque = |v: u8| [v, v.rotate_left(3), !v, 255];
    let black = |v: u8| [0, 0, 0, v];
    let mixed = |v: u8| [v, 17, !v, v];
    let gradients: [fn(u8) -> [u8; 4]; 3] = [opaque, black, mixed];
    for color in gradients {
        let pixels = (0..16 * 16).flat_map(|i| color((i * 71) as u8)).collect();
        let mut image = super::Image::new(16, 16, pixels);
        image.dither = true;
        for (x, width) in [
            (0., 79.),
            (1., 69.),
            (2., 72.),
            (3., 65.),
            (1.25, 67.5),
            (7., 2.),
        ] {
            image.flip_y = !image.flip_y;
            compare_scalar(
                &mut ui,
                Primitive::Image {
                    bounds,
                    clip: Rect {
                        x,
                        y: 1.,
                        width,
                        height: 35.,
                    },
                    image: image.clone(),
                },
            );
        }
    }
}
