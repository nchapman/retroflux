use super::*;

fn mask(width: u32, height: u32, alpha: u8) -> SwashImage {
    SwashImage {
        placement: cosmic_text::Placement {
            width,
            height,
            ..Default::default()
        },
        data: vec![alpha; (width * height) as usize],
        ..Default::default()
    }
}

#[test]
fn new_row_starts_below_the_tallest_glyph() {
    let mut atlas = Atlas::default();
    atlas.insert(&mask(1, 2, 80)).unwrap();
    atlas.insert(&mask(SIDE - 1, 1, 120)).unwrap();
    assert_eq!(atlas.insert(&mask(1, 1, 200)).unwrap(), [0.0, 2.0]);
    assert_eq!(atlas.pixels[SIDE as usize], [255, 255, 255, 80]);
    assert_eq!(atlas.pixels[2 * SIDE as usize], [255, 255, 255, 200]);
}

#[test]
fn atlas_rejects_oversized_glyphs_and_overflow() {
    let mut atlas = Atlas::default();
    assert!(atlas.insert(&mask(SIDE + 1, 1, 255)).is_err());
    atlas.insert(&mask(SIDE, 1, 255)).unwrap();
    assert!(atlas.insert(&mask(1, SIDE, 255)).is_err());
}
