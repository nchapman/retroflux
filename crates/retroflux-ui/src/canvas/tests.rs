use super::*;
use crate::tests::ui;

const BOX: Rect = Rect {
    x: 5.,
    y: 10.,
    width: 120.,
    height: 50.,
};

fn viewport() -> Viewport {
    Viewport::new(640, 480, 240., 1.).unwrap()
}

#[test]
fn clip_is_shared_by_paint_and_targets_without_rescaling_the_source() {
    let mut ui = ui();
    let mut canvas = ui.canvas(viewport());
    canvas.fill(BOX, Color::BLACK, 99.);
    canvas.target(BOX, 1, false);
    canvas.set_clip(Some(Rect {
        x: 25.,
        width: 20.,
        ..BOX
    }));
    canvas.image(BOX, 1, 1, [255; 4].into());
    canvas.target(BOX, 2, true);
    canvas.set_clip(Some(Rect { x: -500., ..BOX }));
    canvas.fill(BOX, Color::WHITE, 0.);
    canvas.target(BOX, 3, true);
    canvas.set_clip(None);
    canvas.target(Rect { x: 100., ..BOX }, 4, false);
    let frame = canvas.finish();
    let [
        Primitive::Rect { radius, .. },
        Primitive::Image { bounds, clip, .. },
    ] = frame.paint.as_slice()
    else {
        panic!("expected two visible layers")
    };
    assert_eq!(*radius, 50.);
    assert_eq!(*bounds, viewport().pixels(BOX));
    assert_eq!((clip.x, clip.width), (50., 40.));
    assert_eq!(frame.confirm(), Some(&2));
    assert_eq!(frame.hit_test(49., 20.), Some(&1));
    assert_eq!(frame.hit_test(90., 20.), Some(&1));
    assert_eq!(frame.hit_test(201., 20.), Some(&4));
    assert_eq!(
        frame.press(50., 20.).unwrap().release(&frame, 89., 20.),
        Some(2)
    );
}

#[test]
fn borrowed_shape_hits_reuse_normalized_text_at_the_byte_limit() {
    let mut ui = ui();
    let style = TextStyle::default();
    let _ = ui.canvas_text("A\r\nB", style, None);
    assert_eq!(ui.canvas_cache.text_bytes, 3);
    ui.canvas_cache.text_bytes = 32 * 1024;
    let _ = ui.canvas_text("A B", style, None);
    assert_eq!(ui.canvas_cache.text_bytes, 32 * 1024);
    let _ = ui.canvas_text("C", style, None);
    assert_eq!(ui.canvas_cache.text_bytes, 1);
    assert_eq!(ui.canvas_cache.shapes.len(), 1);
}

#[test]
fn alignment_uses_natural_advance_and_tint_and_position_reuse_shaping() {
    let mut ui = ui();
    let mut canvas = ui.canvas::<()>(viewport());
    let width = canvas.text_width("A", TextStyle::default());
    for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
        canvas.text(
            BOX,
            "A",
            TextStyle {
                align,
                ..Default::default()
            },
        );
    }
    canvas.text(
        Rect { x: 7., ..BOX },
        "A",
        TextStyle {
            color: Color::BLACK,
            ..Default::default()
        },
    );
    let frame = canvas.finish();
    assert_eq!(ui.canvas_cache.shapes.len(), 4);
    let xs = frame
        .paint
        .iter()
        .map(|p| match p {
            Primitive::Glyph { x, .. } => *x as f32,
            _ => panic!(),
        })
        .collect::<Vec<_>>();
    assert_eq!(xs.len(), 4);
    for (x, expected) in
        xs.into_iter()
            .zip([10., 10. + 120. - width, 10. + 2. * (120. - width), 14.])
    {
        assert!((x - expected).abs() <= 1., "{x} != {expected}");
    }
}

#[test]
fn wrapping_honors_line_budget_spacing_and_hard_breaks() {
    let mut ui = ui();
    for value in ["Test Test Test Test Test Test", "A\nB\nC"] {
        let mut canvas = ui.canvas::<()>(viewport());
        let bounds = Rect {
            width: 55.,
            height: 80.,
            ..BOX
        };
        canvas.text(
            bounds,
            value,
            TextStyle {
                size: 20.,
                line_spacing: 1.5,
                lines: 2,
                ..Default::default()
            },
        );
        let mut ys = Vec::new();
        for p in canvas.finish().paint {
            let Primitive::Glyph { y, clip, .. } = p else {
                panic!()
            };
            assert_eq!(clip, viewport().pixels(bounds));
            ys.push(y);
        }
        ys.dedup();
        assert_eq!(ys.len(), 2);
        assert_eq!(ys[1] - ys[0], 60);
    }
}

#[test]
fn explicit_file_beats_installed_family_and_bad_paths_fall_back() {
    let mut ui = ui();
    let mut canvas = ui.canvas::<()>(viewport());
    for font in [
        None,
        Some(Path::new("fonts/Geist.ttf")),
        Some(Path::new("fonts/Geist-OFL.txt")),
        Some(Path::new("missing.ttf")),
        Some(Path::new("fonts/Geist.ttf")),
    ] {
        canvas.text(
            BOX,
            "A",
            TextStyle {
                font,
                ..Default::default()
            },
        );
    }
    let ids = canvas
        .finish()
        .paint
        .into_iter()
        .map(|p| match p {
            Primitive::Glyph { key, .. } => key.font_id,
            _ => panic!(),
        })
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 5);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(ids[0], ids[2]);
    assert_eq!(ids[0], ids[3]);
    assert_eq!(ids[1], ids[4]);
    assert_eq!(ui.canvas_cache.paths.len(), 3);
    assert_eq!(ui.fonts.db().faces().count(), 2);
    assert!(load_face(Path::new("fonts/Geist.ttf"), 1).is_none());
}

#[test]
#[should_panic(expected = "expected image dimensions in 1..=1024")]
fn transformed_image_validates_even_invisible_sources() {
    let mut ui = ui();
    let mut canvas = ui.canvas::<()>(viewport());
    canvas.transformed_image(
        BOX,
        1025,
        1,
        [0; 4].into(),
        ImageTransform {
            opacity: [0.; 2],
            ..Default::default()
        },
    );
}
