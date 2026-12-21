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
    let prepared = prepare(&mut SwashCache::new(), &mut ui, &frame, Some(1), true).unwrap();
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

#[test]
fn shared_artwork_occupies_only_one_region_per_page() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(crate::Viewport::new(100, 32, 32., 1.).unwrap());
    let pixels: std::sync::Arc<[u8]> = vec![255; 512 * 512 * 4].into();
    for x in 0..100 {
        canvas.image(
            Rect {
                x: x as f32,
                width: 1.,
                height: 32.,
                ..Rect::default()
            },
            512,
            512,
            pixels.clone(),
        );
    }
    let frame = canvas.finish();
    let prepared = prepare(&mut SwashCache::new(), &mut ui, &frame, Some(1), true).unwrap();
    assert_eq!(prepared.quads.len(), 100);
    assert_eq!(prepared.batches[0].0.height, 512);
    assert!(
        prepared
            .quads
            .iter()
            .all(|q| q.atlas == [0., 0., 512., 512.])
    );
}

#[test]
fn page_breaks_invalidate_packed_glyphs_and_artwork() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(crate::Viewport::new(100, 32, 32., 1.).unwrap());
    let bounds = Rect {
        width: 100.,
        height: 32.,
        ..Rect::default()
    };
    let shared: std::sync::Arc<[u8]> = vec![77; 512 * 512 * 4].into();
    canvas.image(bounds, 512, 512, shared.clone());
    canvas.text(bounds, "A", Default::default());
    for i in 1..=6 {
        canvas.image(bounds, 512, 512, vec![i; 512 * 512 * 4].into());
    }
    canvas.text(bounds, "A", Default::default());
    canvas.image(bounds, 512, 512, shared);
    let frame = canvas.finish();
    let prepared = prepare(&mut SwashCache::new(), &mut ui, &frame, Some(4), true).unwrap();
    let (last, range) = prepared.batches.last().unwrap();
    assert!(range.contains(&8) && range.contains(&9));
    let glyph = &prepared.quads[8];
    let image = &prepared.quads[9];
    let start = |q: &Quad| q.atlas[1] as usize * SIDE as usize + q.atlas[0] as usize;
    assert_eq!(last.pixels[start(glyph)][0], 255);
    assert_eq!(last.pixels[start(image)], [77; 4]);
}
