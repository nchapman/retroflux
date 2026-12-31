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

#[test]
fn short_settings_share_centered_buttons_and_full_height_step_targets() {
    let mut ui = ui();
    let view = Viewport::new(1920, 1080, 1080., 1.).unwrap();
    let mut screen = Screen::new(&mut ui, view, Style::Settings);
    let unit = screen.em * 0.94;
    screen.list(&mut ListState::default(), 4, |i| {
        let row = Row::new("Setting", i).steps(i + 4, i + 8);
        match i {
            2 => row.swatch(MINT).trailing(Trailing::Value("Mint".into())),
            3 => row.trailing(Trailing::Binding("L", Some("R"))),
            _ => row.trailing(Trailing::Value(["Stock", "1"][i].into())),
        }
    });
    let frame = screen.finish();
    let target = |i| frame.targets.iter().find(|t| t.action == i).unwrap().bounds;
    for i in 0..4 {
        let (row, left, right) = (target(i), target(i + 4), target(i + 8));
        assert_eq!(left.x, target(4).x);
        assert_eq!(right.x + right.width, row.x + row.width);
        assert!((right.x - left.x - left.width - 5.6 * unit).abs() <= 1.);
        let center = (left.x + left.width + right.x) * 0.5;
        assert_eq!(frame.hit_test(center, row.y + 1.), Some(&i));
        for button in [left, right] {
            assert_eq!((button.y, button.height), (row.y, row.height));
            assert!((button.width - 2.55 * unit).abs() <= 1.);
            let (arrow, image) = frame
                .paint
                .iter()
                .find_map(|p| match p {
                    Primitive::Image { bounds, image, .. }
                        if button.intersect(*bounds) == Some(*bounds) =>
                    {
                        Some((bounds, image))
                    }
                    _ => None,
                })
                .unwrap();
            assert!((arrow.width - 1.15 * unit).abs() <= 1.);
            assert_eq!(
                image.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).max(),
                Some(191)
            );
        }
        if i < 3 {
            let text = frame
                .paint
                .iter()
                .find_map(|p| match p {
                    Primitive::Glyph { clip, .. } if clip.y == row.y && clip.x > left.x => {
                        Some(clip)
                    }
                    _ => None,
                })
                .unwrap();
            let start = if i == 2 {
                let tone = frame
                    .paint
                    .iter()
                    .find_map(|p| match p {
                        Primitive::Rect { bounds, color, .. }
                            if *color == MINT && bounds.intersect(row).is_some() =>
                        {
                            Some(bounds)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!((tone.width - unit).abs() <= 1.);
                assert!((text.x - tone.x - 1.45 * unit).abs() <= 1.);
                tone.x
            } else {
                text.x
            };
            assert!(((start + text.x + text.width) * 0.5 - center).abs() <= 1.);
        }
    }
}

#[test]
fn list_text_uses_the_whole_row_without_overlapping_step_buttons() {
    let mut ui = ui();
    for style in [Style::Library, Style::Settings, Style::Pause] {
        let view = Viewport::new(320, 240, 240., 1.25).unwrap();
        let mut screen = Screen::new(&mut ui, view, style);
        screen.list(&mut ListState::default(), 1, |_| {
            let row = Row::new("A very long localized title for this row", 0);
            if style == Style::Library {
                row.trailing(Trailing::Game {
                    system: "System".into(),
                    favorite: false,
                })
            } else {
                row.steps(1, 2)
                    .swatch(MINT)
                    .trailing(Trailing::Value("A very long localized value".into()))
            }
        });
        let frame = screen.finish();
        let row = frame.targets[0].bounds;
        let mut clips = frame
            .paint
            .iter()
            .filter_map(|p| match p {
                Primitive::Glyph { clip, .. } => Some(*clip),
                _ => None,
            })
            .collect::<Vec<_>>();
        clips.dedup();
        clips.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(clips.len(), 2);
        for clip in &clips {
            assert_eq!((clip.y, clip.height), (row.y, row.height));
            assert!(clip.width > 0.);
            for step in &frame.targets[1..] {
                assert!(clip.intersect(step.bounds).is_none());
            }
        }
        assert!(clips[0].intersect(clips[1]).is_none());
        assert!(clips[0].width >= row.width * 0.2);
    }
}

#[test]
fn portrait_settings_cap_the_minimum_and_picker_keeps_a_leading_sample() {
    let mut ui = ui();
    let view = Viewport::new(320, 480, 480., 1.25).unwrap();
    let mut screen = Screen::new(&mut ui, view, Style::Settings);
    screen.list(&mut ListState::default(), 1, |_| {
        Row::new("Scale", 0)
            .steps(1, 2)
            .trailing(Trailing::Value("1".into()))
    });
    let frame = screen.finish();
    let left = frame.targets[1].bounds;
    let right = frame.targets[2].bounds;
    assert!((right.x - left.x - left.width - 320. * 0.16).abs() <= 1.);

    let mut screen = Screen::new(&mut ui, view, Style::Settings);
    let em = screen.em * 0.95 * view.scale();
    let sample = Color::rgb(255, 0, 0);
    screen.picker(
        "Accent",
        &mut ListState::default(),
        1,
        |_| {
            Row::new("A long localized color name", 0)
                .swatch(sample)
                .trailing(Trailing::Check)
        },
        [],
    );
    let frame = screen.finish();
    assert_eq!(frame.targets.len(), 1);
    let row = frame.targets[0].bounds;
    let tone = frame
        .paint
        .iter()
        .find_map(|p| match p {
            Primitive::Rect { bounds, color, .. } if *color == sample => Some(bounds),
            _ => None,
        })
        .unwrap();
    assert!((tone.x - row.x - 0.81 * em).abs() <= 1.);
    assert!((tone.width - 0.82 * em).abs() <= 1.);
}
