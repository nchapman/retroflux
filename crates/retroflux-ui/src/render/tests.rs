use super::*;

fn mask(atlas: &mut Atlas, width: u32, height: u32, alpha: u8) -> Result<[f32; 4], String> {
    atlas.insert(
        width,
        height,
        SwashContent::Mask,
        &vec![alpha; (width * height) as usize],
    )
}

#[test]
fn new_row_starts_below_the_tallest_glyph() {
    let mut atlas = Atlas::default();
    mask(&mut atlas, 1, 2, 80).unwrap();
    mask(&mut atlas, SIDE - 1, 1, 120).unwrap();
    assert_eq!(mask(&mut atlas, 1, 1, 200).unwrap(), [0.0, 2.0, 1.0, 1.0]);
    assert_eq!(atlas.pixels[SIDE as usize], [255, 255, 255, 80]);
    assert_eq!(atlas.pixels[2 * SIDE as usize], [255, 255, 255, 200]);
}

#[test]
fn atlas_rejects_oversized_glyphs_and_overflow() {
    let mut atlas = Atlas::default();
    assert!(mask(&mut atlas, SIDE + 1, 1, 255).is_err());
    mask(&mut atlas, SIDE, 1, 255).unwrap();
    assert!(mask(&mut atlas, 1, SIDE, 255).is_err());
}

#[test]
fn color_rows_preserve_straight_alpha_and_neighboring_masks() {
    let mut atlas = Atlas::default();
    mask(&mut atlas, 1, 2, 80).unwrap();
    let region = atlas
        .insert(1, 2, SwashContent::Color, &[255, 0, 0, 128, 0, 255, 0, 0])
        .unwrap();
    assert_eq!(region, [1.0, 0.0, 1.0, 2.0]);
    assert_eq!(atlas.pixels[1], [255, 0, 0, 128]);
    assert_eq!(atlas.pixels[SIDE as usize], [255, 255, 255, 80]);
    assert_eq!(atlas.pixels[SIDE as usize + 1], [0, 255, 0, 0]);
}

#[test]
fn preparation_preserves_paint_order_and_unclipped_source_bounds() {
    let mut ui = crate::tests::ui();
    let viewport = crate::Viewport::new(64, 32, 32., 1.).unwrap();
    let mut frame = ui.layout(viewport, crate::text::<()>("A", 16.));
    let bounds = Rect {
        x: -2.,
        y: 1.,
        width: 80.,
        height: 40.,
    };
    let clip = Rect {
        x: -1.,
        y: 2.5,
        width: 12.,
        height: 40.,
    };
    frame.paint.push(Primitive::Rect {
        bounds,
        clip,
        color: crate::Color::BLACK,
        radius: 4.,
    });
    frame.paint.push(Primitive::Image {
        bounds,
        clip,
        image: crate::element::Image {
            width: 1,
            height: 1,
            pixels: [12, 34, 56, 78].into(),
        },
    });
    let prepared = prepare(&mut SwashCache::new(), &mut ui, &frame, 1).unwrap();
    assert_eq!(prepared.viewport, [64, 32]);
    assert_eq!(prepared.batches.len(), 1);
    let (atlas, range) = &prepared.batches[0];
    assert_eq!(range, &(0..3));
    let [glyph, rect, image] = prepared.quads.as_slice() else {
        panic!("expected three quads")
    };
    assert!(glyph.radius < 0. && glyph.atlas[2] > 1.);
    assert_eq!(rect.radius, 4.);
    assert_eq!(image.visible, [0., 2.5, 11., 32.]);
    assert_eq!(image.bounds, [-2., 1., 80., 40.]);
    assert_eq!(atlas.pixels[image.atlas[0] as usize], [12, 34, 56, 78]);
}
