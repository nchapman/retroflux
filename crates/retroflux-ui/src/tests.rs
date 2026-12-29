use super::*;

pub(super) fn ui() -> Ui {
    // Don't depend on the workstation's fonts or locale.
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(include_bytes!("../fonts/Geist.ttf").to_vec());
    db.set_sans_serif_family("Geist");
    Ui {
        canvas_cache: Default::default(),
        fonts: cosmic_text::FontSystem::new_with_locale_and_db("en".into(), db),
    }
}

fn viewport(zoom: f32) -> Viewport {
    Viewport::new(640, 480, 480.0, zoom).unwrap()
}

#[test]
fn centered_text_uses_the_same_metrics_as_natural_width() {
    let mut ui = ui();
    let width = ui.text_width("Test", 26.0, true);
    assert!(width > 20.0 && width < 100.0);
    let frame = ui.layout(viewport(1.0), text::<()>("Test", 26.0).bold().center_text());
    let first = frame
        .paint
        .iter()
        .find_map(|p| match p {
            Primitive::Glyph { x, .. } => Some(*x as f32),
            _ => None,
        })
        .unwrap();
    assert!((first - (640.0 - width) / 2.0).abs() < 2.0);
}

#[test]
fn paragraph_wraps_without_displacing_the_next_row() {
    let mut ui = ui();
    let frame = ui.layout(
        viewport(1.0),
        column([
            paragraph("Test\nTest Test Test Test", 20.0, 2).width(56.0),
            row([]).height(32.0).on_click(1),
        ]),
    );
    assert_eq!(frame.hit_test(8.0, 49.0), None);
    assert_eq!(frame.hit_test(8.0, 51.0), Some(&1));
    let mut lines = std::collections::BTreeSet::new();
    for primitive in frame.paint {
        if let Primitive::Glyph { y, .. } = primitive {
            lines.insert(y);
        }
    }
    assert_eq!(lines.len(), 2);
}

#[test]
fn wrapped_lines_start_at_the_same_edge_at_every_width() {
    let mut ui = ui();
    // Somewhere in this range the space at the wrap no longer fits its line.
    for width in 40..120 {
        let frame = ui.layout(
            viewport(1.0),
            column([paragraph::<()>("Test Test Test Test", 20.0, 2).width(width as f32)]),
        );
        let mut starts = std::collections::BTreeMap::new();
        for primitive in frame.paint {
            if let Primitive::Glyph { key, x, y, .. } = primitive {
                starts.entry(y).or_insert((x, key.glyph_id));
            }
        }
        // Both lines start with the T, not the space before it.
        let starts: Vec<_> = starts.into_values().collect();
        assert_eq!(starts.len(), 2, "width {width}");
        assert_eq!(starts[0], starts[1], "width {width}");
    }
}

#[test]
fn density_and_aspect_do_not_distort_the_design() {
    assert_eq!(viewport(1.25).logical_size(), (512.0, 384.0));
    for (w, h) in [(320, 240), (640, 480), (1280, 960)] {
        assert_eq!(
            Viewport::new(w, h, 480.0, 1.0).unwrap().logical_size(),
            (640.0, 480.0)
        );
    }
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let (width, height) = Viewport::new(w, h, 480.0, 1.0).unwrap().logical_size();
        assert!((width - 853.3333).abs() < 0.001);
        assert_eq!(height, 480.0);
    }
    assert!(Viewport::new(0, 480, 480.0, 1.0).is_none());
    for scale in [0.0, -1.0, f32::INFINITY, f32::NAN] {
        assert!(Viewport::new(640, 480, 480.0, scale).is_none());
    }
}

#[test]
fn nested_targets_use_the_same_clipped_bounds_for_press_and_release() {
    let mut ui = ui();
    let button = text("A", 24.0).width(40.0).padding_x(8.0).on_click("inner");
    let frame = ui.layout(
        viewport(1.25),
        column([
            row([button, spacer()])
                .height(48.0)
                .on_click("outer")
                .focused(true),
            row([]).height(48.0).on_click("outer"),
        ]),
    );
    assert_eq!(frame.confirm(), Some(&"outer"));
    assert_eq!(frame.hit_test(1.0, 30.0), Some(&"inner"));
    assert_eq!(frame.hit_test(50.0, 30.0), Some(&"outer"));
    assert_eq!(frame.hit_test(1.0, 120.0), None);
    assert_eq!(
        frame.press(1.0, 30.0).unwrap().release(&frame, 49.0, 30.0),
        Some("inner")
    );
    assert_eq!(
        frame.press(1.0, 30.0).unwrap().release(&frame, 55.0, 30.0),
        None
    );
    assert_eq!(
        frame.press(80.0, 30.0).unwrap().release(&frame, 80.0, 90.0),
        None
    );
}

#[test]
fn only_visible_rows_are_built_and_resize_preserves_the_selected_message() {
    let mut ui = ui();
    let mut state = ListState::default();
    let mut draw = |state: &mut ListState, zoom| {
        let mut built = Vec::new();
        let rows = list(state, 10_000, 48.0, |index, _| {
            built.push(index);
            row([]).on_click(index)
        });
        let frame = ui.layout(
            viewport(zoom),
            column([rows, row([]).height(48.0)]).padding(12.0),
        );
        assert_eq!(built, state.visible().collect::<Vec<_>>());
        frame
    };
    let frame = draw(&mut state, 1.0);
    assert_eq!(state.visible(), 0..8);
    assert_eq!(frame.confirm(), Some(&0));
    assert!(state.navigate(Navigation::PageDown));
    assert_eq!(state.selected(), Some(8));
    assert_eq!(state.visible(), 1..9);
    state.navigate(Navigation::Last);
    let frame = draw(&mut state, 1.25);
    assert_eq!(state.visible(), 9994..10_000);
    assert_eq!(frame.hit_test(20.0, 374.0), frame.confirm());
    assert_eq!(frame.confirm(), Some(&9999));
    assert_eq!(frame.hit_test(20.0, 375.0), None);
    assert!(!state.navigate(Navigation::Down));
    draw(&mut state, 1.0);
    assert_eq!(state.visible(), 9992..10_000);
}

#[test]
fn scroll_indicators_follow_the_current_page_and_disappear_when_it_fits() {
    let mut ui = ui();
    let mut state = ListState::default();
    let mut draw = |state: &mut ListState, count, height| {
        let rows = list(state, count, 40.0, |i, _| row([]).on_click(i)).scroll_indicators(
            8.0,
            row([]).on_click(100),
            row([]).on_click(101),
        );
        ui.layout(
            Viewport::new(320, height, height as f32, 1.0).unwrap(),
            rows,
        )
    };
    let first = draw(&mut state, 10, 136);
    assert_eq!(state.visible(), 0..3);
    assert_eq!(first.hit_test(10.0, 4.0), None);
    assert_eq!(first.hit_test(10.0, 132.0), Some(&101));
    state.navigate(Navigation::PageDown);
    let middle = draw(&mut state, 10, 136);
    assert_eq!(middle.hit_test(10.0, 4.0), Some(&100));
    assert_eq!(middle.hit_test(10.0, 132.0), Some(&101));
    assert_eq!(middle.confirm(), Some(&3));
    state.navigate(Navigation::Last);
    let last = draw(&mut state, 10, 136);
    assert_eq!(last.hit_test(10.0, 4.0), Some(&100));
    assert_eq!(last.hit_test(10.0, 132.0), None);
    let resized = draw(&mut state, 10, 400);
    assert_eq!(resized.hit_test(10.0, 4.0), Some(&0));
    assert_eq!(resized.hit_test(10.0, 396.0), Some(&9));
    let tiny = draw(&mut state, 10, 32);
    assert_eq!(tiny.hit_test(10.0, 4.0), Some(&9));
    assert_eq!(draw(&mut state, 0, 136).hit_test(10.0, 4.0), None);
}

#[test]
fn empty_and_shrinking_lists_have_no_stale_targets() {
    let mut ui = ui();
    let mut state = ListState::default();
    let mut draw = |state: &mut ListState, count| {
        ui.layout(
            viewport(1.0),
            list(state, count, 60.0, |i, _| row([]).on_click(i)),
        )
    };
    draw(&mut state, 80);
    state.navigate(Navigation::Last);
    assert_eq!(draw(&mut state, 2).confirm(), Some(&1));
    let empty = draw(&mut state, 0);
    assert_eq!(empty.hit_test(10.0, 10.0), None);
    assert_eq!(empty.confirm(), None);
    assert_eq!(state.selected(), None);
    assert!(!state.navigate(Navigation::PageDown));
}

#[test]
fn two_lists_keep_their_cursors_but_only_the_active_one_gets_confirm() {
    let mut ui = ui();
    let mut left = ListState::new(14);
    let mut right = ListState::new(5);
    let frame = ui.layout(
        viewport(1.0),
        row([
            list(&mut left, 20, 48.0, |index, _| {
                row([]).on_click(("left", index))
            }),
            list(&mut right, 12, 60.0, |index, _| {
                text("item", 20.0).on_click(("right", index))
            })
            .focused(false),
        ]),
    );
    assert_eq!(frame.confirm(), Some(&("left", 14)));
    assert_eq!(frame.hit_test(400.0, 310.0), Some(&("right", 5)));
    assert_eq!(right.visible(), 0..8);
    assert_eq!(left.visible(), 5..15);
}

#[test]
fn long_labels_shrink_without_stealing_space_from_a_trailing_control() {
    let mut ui = ui();
    let frame = ui.layout(
        viewport(1.0),
        row([
            text("Long title ".repeat(200), 28.0).grow(),
            text("A", 28.0).padding_x(16.0).on_click(()),
        ]),
    );
    assert!(frame.paint.len() < 100);
    assert_eq!(frame.hit_test(620.0, 240.0), Some(&()));
    assert_eq!(frame.hit_test(570.0, 240.0), None);
}

#[test]
fn image_uses_padded_content_bounds_and_shares_pixels_with_the_frame() {
    use std::sync::Arc;

    let pixels: Arc<[u8]> = [1, 2, 3, 4].into();
    let thumbnail = image::<()>(1, 1, pixels.clone())
        .width(40.0)
        .height(24.0)
        .padding(4.0);
    let frame = ui().layout(viewport(1.25), column([thumbnail]));
    let [
        Primitive::Image {
            bounds,
            clip,
            image,
        },
    ] = frame.paint.as_slice()
    else {
        panic!("expected one thumbnail");
    };
    assert_eq!(
        *bounds,
        Rect {
            x: 5.0,
            y: 5.0,
            width: 40.0,
            height: 20.0
        }
    );
    assert_eq!(clip, bounds);
    assert_eq!((image.width, image.height), (1, 1));
    assert!(Arc::ptr_eq(&image.pixels, &pixels));
}

#[test]
fn image_requires_valid_dimensions_and_tightly_packed_rgba() {
    for (w, h) in [(0, 1), (1, 0), (513, 1), (1, 513)] {
        let pixels = vec![0; (w * h * 4) as usize];
        assert!(std::panic::catch_unwind(|| image::<()>(w, h, pixels.into())).is_err());
    }
    for len in [7, 9] {
        assert!(std::panic::catch_unwind(|| image::<()>(2, 1, vec![0; len].into())).is_err());
    }
    let _ = image::<()>(512, 512, vec![0; 512 * 512 * 4].into());
}
