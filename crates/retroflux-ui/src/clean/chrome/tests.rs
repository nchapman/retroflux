use super::*;
use crate::{Primitive, Viewport, clean::ui};

#[test]
fn detail_body_fits_whole_rows_without_extra_list_insets() {
    let mut ui = ui();
    for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
        let view = Viewport::new(w, h, 480., 1.).unwrap();
        for (style, rows) in [(Style::Library, 10), (Style::Settings, 8)] {
            let mut screen = Screen::new(&mut ui, view, style);
            screen.header(Header {
                title: "Library",
                ..Header::default()
            });
            if style == Style::Settings {
                screen.tabs(&["Audio", "Video"], 0, |i| i);
                screen.footer("Output rate", []);
            } else {
                screen.footer("", []);
            }
            let body = screen.body();
            let mut cursor = crate::ListState::default();
            screen.list(&mut cursor, 100, |i| super::super::Row::new("Example", i));
            assert_eq!(cursor.visible().len(), rows, "{w}x{h}: {style:?}");
            let title = screen
                .finish()
                .paint
                .iter()
                .find_map(|p| match p {
                    Primitive::Glyph { clip, .. } => Some(*clip),
                    _ => None,
                })
                .unwrap();
            if style == Style::Library {
                let gap = view.pixels(body).y - title.y - title.height;
                assert!((gap - title.y).abs() <= 1.);
            }
        }
    }
}

#[test]
fn only_pause_places_the_system_below_the_game_and_keeps_status_clear() {
    let mut ui = ui();
    let view = Viewport::new(360, 780, 480., 1.25).unwrap();
    for style in [Style::Library, Style::Settings, Style::Pause] {
        let mut screen = Screen::<()>::new(&mut ui, view, style);
        screen.header(Header {
            title: &"Long title ".repeat(20),
            context: "Game system",
            status: "Very long host status",
            battery: Some(32),
            charging: true,
            ..Header::default()
        });
        let body = view.pixels(screen.body());
        let frame = screen.finish();
        let mut clips = frame
            .paint
            .iter()
            .filter_map(|p| match p {
                Primitive::Glyph { clip, .. } => Some(*clip),
                _ => None,
            })
            .collect::<Vec<_>>();
        clips.dedup();
        clips.sort_by(|a, b| b.height.total_cmp(&a.height));
        let title = clips[0];
        assert_eq!(title.x, body.x);
        assert_eq!(clips.len(), if style == Style::Pause { 3 } else { 2 });
        assert!(clips.iter().any(|c| c.x >= title.x + title.width));
        assert_eq!(
            clips
                .iter()
                .any(|c| c.y >= title.y + title.height && c.y + c.height <= body.y),
            style == Style::Pause
        );
    }
}

#[test]
fn settings_notes_wrap_above_a_fixed_legend_without_moving_the_body() {
    let mut ui = ui();
    for (w, h, zoom) in [(320, 240, 1.25), (360, 780, 1.), (1280, 720, 1.)] {
        let view = Viewport::new(w, h, 480., zoom).unwrap();
        let mut previous = None;
        let long = "Much longer help. ".repeat(40);
        for (help, expected) in [("", 0), ("Short", 1), (long.as_str(), 2)] {
            let mut screen = Screen::new(&mut ui, view, Style::Settings);
            screen.header(Header {
                title: "Game settings",
                ..Header::default()
            });
            screen.tabs(&["Audio", "Controls", "Save"], 1, |i| i);
            screen.footer(
                help,
                [Hint::new("B", "Back", 3), Hint::new("A", "Change", 4)],
            );
            let body = view.pixels(screen.body());
            let frame = screen.finish();
            let legend = frame.targets.last().unwrap().bounds;
            if let Some(old) = previous.replace((body, legend)) {
                assert_eq!(old, (body, legend));
            }
            let mut lines = vec![];
            for p in frame.paint {
                if let Primitive::Glyph { clip, color, y, .. } = p
                    && color == SECONDARY
                {
                    assert!(clip.y >= body.y + body.height);
                    assert!(clip.y + clip.height <= legend.y);
                    assert_eq!(clip.x + clip.width, body.x + body.width);
                    lines.push(y);
                }
            }
            lines.dedup();
            assert_eq!(lines.len(), expected);
        }
    }
}

#[test]
fn crowded_tabs_keep_the_active_label_and_wrap_the_shoulders() {
    let mut ui = ui();
    let view = Viewport::new(320, 240, 480., 1.25).unwrap();
    let names = ["Long category name"; 500];
    for active in [0, 250, 499] {
        let mut screen = Screen::new(&mut ui, view, Style::Settings);
        screen.tabs(&names, active, |i| i);
        let frame = screen.finish();
        assert_eq!(frame.targets[0].action, (active + 499) % 500);
        assert_eq!(frame.targets[1].action, (active + 1) % 500);
        assert!(frame.targets[2..].iter().any(|t| t.action == active));
        for t in &frame.targets {
            let r = t.bounds;
            assert_eq!(
                frame.hit_test(r.x + r.width / 2., r.y + r.height / 2.),
                Some(&t.action)
            );
        }
    }
}

#[test]
fn pause_slot_controls_stay_inside_the_body_and_clear_of_legend() {
    let mut ui = ui();
    for (w, h) in [(320, 240), (720, 720), (1280, 720), (360, 780)] {
        let view = Viewport::new(w, h, 480., 1.25).unwrap();
        let mut screen = Screen::new(&mut ui, view, Style::Pause);
        screen.header(Header {
            title: "Game",
            context: "System",
            ..Header::default()
        });
        screen.footer("", [Hint::new("B", "Back", 1), Hint::new("A", "Select", 2)]);
        let body = view.pixels(screen.body());
        screen.slots(0, None, "Empty slot", &[false; 10], [3, 4], |i| 5 + i);
        let frame = screen.finish();
        assert_eq!(frame.targets.len(), 14);
        for target in &frame.targets[2..] {
            assert_eq!(target.bounds.intersect(body), Some(target.bounds));
            assert!(
                frame.targets[..2]
                    .iter()
                    .all(|legend| legend.bounds.intersect(target.bounds).is_none())
            );
        }
    }
}
