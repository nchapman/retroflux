use super::*;
use crate::render::prepare;
use crate::{Rect, Viewport};
use cosmic_text::SwashCache;

#[test]
fn warm_motion_skips_uploads_and_a_replaced_card_only_updates_its_slot() {
    let mut ui = crate::tests::ui();
    let mut swash = SwashCache::new();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut cards: Vec<Arc<[u8]>> = (0..6).map(|i| vec![i; 512 * 384 * 4].into()).collect();
    let mut previous = Resident::default();
    for step in 0..4 {
        if step == 2 {
            Arc::make_mut(&mut cards[4])[0] = 99;
        } else if step == 3 {
            cards.swap(0, 4);
        }
        let mut canvas = ui.canvas::<()>(viewport);
        for (i, pixels) in cards.iter().enumerate() {
            let bounds = Rect {
                x: i as f32 * 80. - step as f32,
                y: 50.,
                width: 120.,
                height: 90.,
            };
            canvas.image(bounds, 512, 384, pixels.clone());
        }
        let bounds = Rect {
            width: 128.,
            height: 40.,
            ..Rect::default()
        };
        canvas.text(bounds, "A", Default::default());
        canvas.image(bounds, 512, 384, cards[5].clone());
        let frame = canvas.finish();
        let mut prepared = prepare(&mut swash, &mut ui, &frame, Some(4), false).unwrap();
        let plan = Plan::build(&mut prepared, &previous).unwrap();
        assert_eq!(plan.runs, [(0, 0..4), (1, 4..6), (0, 6..7), (1, 7..8)]);
        assert_eq!(plan.uploads.len(), [6, 0, 1, 2][step]);
        if step == 2 {
            assert_eq!(plan.uploads[0].image.pixels[0], 99);
        }
        previous = plan.resident;
    }
}

#[test]
fn large_views_can_still_stream_within_the_four_page_limit() {
    let mut ui = crate::tests::ui();
    let mut canvas = ui.canvas::<()>(Viewport::new(640, 480, 480., 1.).unwrap());
    for i in 0..9 {
        canvas.image(
            Rect {
                width: 32.,
                height: 32.,
                ..Rect::default()
            },
            512,
            512,
            vec![i; 512 * 512 * 4].into(),
        );
    }
    let frame = canvas.finish();
    let mut swash = SwashCache::new();
    let mut prepared = prepare(&mut swash, &mut ui, &frame, Some(4), false).unwrap();
    assert!(Plan::build(&mut prepared, &Resident::default()).is_none());
    let packed = prepare(&mut swash, &mut ui, &frame, Some(4), true).unwrap();
    assert_eq!(packed.batches.len(), 3);
}
