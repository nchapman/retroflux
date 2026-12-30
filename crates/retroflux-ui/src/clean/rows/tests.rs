use super::*;
use crate::clean::{MINT, PanelRow, ui};
use crate::{Frame, Navigation, Primitive, Viewport};
use std::time::{Duration, Instant};

fn slide(
    style: Style,
    draw: impl Fn(&mut Screen<'_, usize>, &mut ListState),
) -> (Frame<usize>, Frame<usize>) {
    let mut ui = ui();
    let view = Viewport::new(640, 480, 480., 1.).unwrap();
    let start = Instant::now();
    let mut sample = |state: &mut ListState, ms| {
        let mut screen = Screen::new(&mut ui, view, style);
        screen.animate_at(start + Duration::from_millis(ms));
        draw(&mut screen, state);
        screen.finish()
    };
    let mut state = ListState::default();
    sample(&mut state, 0);
    assert!(state.navigate_animated(Navigation::Down, false, start));
    (sample(&mut state, 20), sample(&mut state, 100))
}

// At 20 ms the accent cuts through the text and icons on both rows. Each
// clipped pass should look like the destination, except for its contrast.
fn assert_slices(moving: &Frame<usize>, settled: &Frame<usize>, icon_counts: [usize; 2]) {
    let band = moving
        .paint
        .iter()
        .find_map(|p| match p {
            Primitive::Rect { bounds, color, .. } if *color == MINT => Some(*bounds),
            _ => None,
        })
        .unwrap();
    for (id, count) in icon_counts.into_iter().enumerate() {
        let row = settled
            .targets
            .iter()
            .find(|t| t.action == id)
            .unwrap()
            .bounds;
        let glyphs = |frame: &Frame<usize>, tint: Option<Color>| {
            frame
                .paint
                .iter()
                .filter_map(|p| match p {
                    Primitive::Glyph {
                        key,
                        x,
                        y,
                        clip,
                        color,
                    } if clip.intersect(row).is_some() && tint.is_none_or(|c| c == *color) => {
                        if tint.is_some() {
                            assert_eq!(clip.intersect(band), (*color == INK).then_some(*clip));
                        }
                        Some((*key, *x, *y))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let icons = |frame: &Frame<usize>, tint: Option<Color>| {
            frame
                .paint
                .iter()
                .filter_map(|p| match p {
                    Primitive::Image { bounds, clip, .. }
                        if row.intersect(*bounds) == Some(*bounds)
                            && tint
                                .is_none_or(|c| (c == INK) == clip.intersect(band).is_some()) =>
                    {
                        Some(*bounds)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let expected_icons = icons(settled, None);
        assert_eq!(expected_icons.len(), count);
        let expected = glyphs(settled, None);
        assert!(!expected.is_empty());
        for tint in [INK, WHITE] {
            assert_eq!(
                icons(moving, Some(tint)),
                expected_icons,
                "row {id}, {tint:?}"
            );
            assert!(glyphs(moving, Some(tint)) == expected, "row {id}, {tint:?}");
        }
    }
}

#[test]
fn moving_accent_keeps_settings_text_and_step_targets_at_their_destination() {
    let (moving, settled) = slide(Style::Settings, |screen, state| {
        screen.list(state, 2, |i| {
            Row::new(["Game Transition", "Accent Color"][i], i)
                .trailing(Trailing::Value(["Reveal", "Mint"][i].into()))
                .steps(i + 2, i + 4)
        });
    });
    assert_eq!(moving.targets, settled.targets);
    assert_slices(&moving, &settled, [2, 2]);
}

#[test]
fn switch_and_binding_invert_their_colors_only_inside_the_accent() {
    let (moving, settled) = slide(Style::Settings, |screen, state| {
        screen.list(state, 2, |i| match i {
            0 => Row::new("Sound", i).trailing(Trailing::Switch(true)),
            _ => Row::new("Menu", i)
                .trailing(Trailing::Binding("L", Some("R")))
                .steps(2, 3),
        });
    });
    assert_eq!(moving.targets, settled.targets);
    assert_slices(&moving, &settled, [0, 2]);
    // Track, knob and both keycap borders/interiors each span the split.
    let colors = |tint| {
        moving
            .paint
            .iter()
            .filter(|p| matches!(p, Primitive::Rect { color, .. } if *color == tint))
            .count()
    };
    assert_eq!(colors(INK), 4);
    assert_eq!(colors(WHITE), 2);
    assert_eq!(colors(Color::rgb(30, 38, 44)), 2);
}

#[test]
fn only_the_destination_has_a_chevron_on_both_sides_of_the_accent() {
    for style in [Style::Pause, Style::Library] {
        let (moving, settled) = slide(style, |screen, state| {
            screen.list(state, 2, |i| {
                Row::new(["Resume", "Settings"][i], i).trailing(Trailing::Chevron)
            });
        });
        assert_slices(&moving, &settled, [0, 1]);
    }
}

#[test]
fn selecting_a_pause_action_does_not_add_a_navigation_chevron() {
    let (moving, settled) = slide(Style::Pause, |screen, state| {
        screen.list(state, 2, |i| Row::new(["Resume", "Reset"][i], i));
    });
    assert_slices(&moving, &settled, [0, 0]);
}

#[test]
fn choice_panel_keeps_destination_weights_across_the_accent() {
    let (moving, settled) = slide(Style::Library, |screen, state| {
        screen.choice_panel(
            "Library",
            "Sort by",
            state,
            ["Title", "Last Played"]
                .into_iter()
                .enumerate()
                .map(|(action, label)| PanelRow {
                    label,
                    icon: None,
                    trailing: None,
                    action,
                }),
            2,
            3,
        );
    });
    assert_slices(&moving, &settled, [0, 0]);
}
