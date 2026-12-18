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
