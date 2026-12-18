use super::*;

fn ui() -> Ui {
    // Don't depend on the workstation's fonts or locale.
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(include_bytes!("../examples/launcher/fonts/InterTight.ttf").to_vec());
    db.set_sans_serif_family("Inter Tight");
    Ui {
        fonts: cosmic_text::FontSystem::new_with_locale_and_db("en".into(), db),
    }
}

fn viewport(zoom: f32) -> Viewport {
    Viewport::new(640, 480, 480.0, zoom).unwrap()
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
