use super::*;
use crate::Navigation;

#[cfg(feature = "software")]
#[test]
fn clean_body_matches_studio_ink_without_widening_rows() {
    let mut ui = ui();
    let viewport = Viewport::new(1920, 1080, 480., 1.).unwrap();
    let mut canvas = ui.canvas::<()>(viewport);
    let scale = viewport.scale();
    let style = label(34.776 / scale, 520, WHITE);
    let width = canvas.text_width("Accent Color", style) * scale;
    canvas.text(
        rect(0., 0., 300. / scale, 75. / scale),
        "Accent Color",
        style,
    );
    let frame = canvas.finish();
    let pixels = crate::SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
    // Sum coverage, not a bitmap hash: allow subpixel and hinting differences
    // around Studio's 1,981 opaque-equivalent pixels at 1080p and 100%.
    let ink = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from(p[3]))
        .sum::<u32>()
        / 255;
    assert!((1900..=2070).contains(&ink), "ink: {ink}");
    assert!((201.0..=207.0).contains(&width), "width: {width}");
}

#[test]
fn system_names_keep_their_final_letters_at_large_zoom() {
    let mut ui = ui();
    let view = Viewport::new(480, 565, 480., 1.5625).unwrap();
    let glyphs = |frame: crate::Frame<()>| {
        frame
            .paint
            .into_iter()
            .filter_map(|p| match p {
                crate::Primitive::Glyph { key, .. } => Some(key.glyph_id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for name in ["Master System", "Neo Geo CD JP", "Super Game Boy"] {
        let mut reference = ui.canvas::<()>(view);
        reference.text(rect(0., 0., 400., 40.), name, label(18., 630, WHITE));
        let expected = glyphs(reference.finish());
        let mut screen = Screen::new(&mut ui, view, Style::Library);
        screen.systems(&mut ListState::default(), 1, [(); 2], |_| SystemTile {
            name: name.into(),
            icon: SystemIcon::Generic,
            games: None,
            action: (),
        });
        assert_eq!(glyphs(screen.finish()), expected, "{name}");
    }
}

#[cfg(feature = "software")]
fn system_page(
    ui: &mut crate::Ui,
    width: u32,
    height: u32,
    zoom: f32,
    index: usize,
) -> crate::Frame<usize> {
    use SystemIcon::*;
    let view = Viewport::new(width, height, 480., zoom).unwrap();
    let mut screen = Screen::new(ui, view, Style::Library);
    screen.header(Header {
        title: "Library",
        ..Default::default()
    });
    screen.footer(
        "",
        [Hint::new("+", "Settings", 14), Hint::new("A", "Open", 15)],
    );
    let icons = [
        GameBoy,
        GameBoyAdvance,
        GameCube,
        N64,
        Nes,
        Snes,
        Pico8,
        Dreamcast,
        Genesis,
    ];
    screen.systems(&mut ListState::new(index), 12, [12, 13], |i| SystemTile {
        icon: icons[i % icons.len()],
        name: "Game Boy".into(),
        games: Some(3),
        action: i,
    });
    screen.finish()
}

#[cfg(feature = "software")]
#[test]
fn nine_distinct_systems_fit_the_software_image_budget_at_high_dpi() {
    let mut ui = ui();
    let frame = system_page(&mut ui, 2400, 2900, 1.25, 0);
    assert_eq!(frame.targets.iter().filter(|t| t.action < 12).count(), 9);
    crate::SoftwareRenderer::default()
        .draw_overlay(&mut ui, &frame)
        .unwrap();
}

#[cfg(feature = "software")]
#[test]
fn clean_focus_changes_the_tile_and_shadows_but_not_the_pad() {
    let mut ui = ui();
    let mut render = |index| {
        let frame = system_page(&mut ui, 852, 639, 1., index);
        crate::SoftwareRenderer::default()
            .draw_overlay(&mut ui, &frame)
            .unwrap()
    };
    let first = render(0);
    let second = render(1);
    let pixel = |frame: &[u8], x: usize, y: usize| -> [u8; 3] {
        let start = 4 * (y * 852 + x);
        frame[start..start + 3].try_into().unwrap()
    };
    // Mint Studio samples at 4:3, including the ring, outer glow and
    // raised pad. Allow rounding and Gaussian approximation differences.
    for (x, y, expected) in [
        (60, 173, [105, 238, 209]),
        (53, 173, [25, 32, 39]),
        (78, 319, [23, 33, 41]),
        (164, 108, [54, 81, 81]),
        (164, 198, [49, 135, 124]),
        (164, 206, [48, 73, 75]),
        (164, 225, [51, 78, 77]),
    ] {
        let color = pixel(&first, x, y);
        assert!(
            color.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3),
            "{x},{y}: {color:?}"
        );
    }
    assert_ne!(pixel(&first, 60, 173), pixel(&second, 60, 173));
    // Include the lower buttons, but skip the rounded bottom-right
    // corner where the tile shows through the antialiased silhouette.
    for y in 116..200 {
        let right = if y < 188 { 203 } else { 196 };
        for x in 148..right {
            assert_eq!(pixel(&first, x, y), pixel(&second, x, y));
        }
    }
}

#[test]
fn modal_replaces_the_lower_targets_and_focus() {
    let mut ui = ui();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut screen = Screen::new(&mut ui, viewport, Style::Pause);
    screen.list(&mut ListState::default(), 1, |_| Row::new("Quit Game", 0));
    screen.confirm("Quit Game?", "Unsaved progress will be lost.", 1, 2);
    let frame = screen.finish();
    assert_eq!(frame.confirm(), Some(&2));
    assert_eq!(frame.hit_test(80., 240.), None);
    assert!(frame.targets.iter().any(|t| t.action == 1));
}

#[test]
fn side_preview_preserves_aspect_and_keeps_the_list_interactive() {
    use crate::Primitive;
    use std::sync::Arc;

    let mut ui = ui();
    let view = Viewport::new(960, 540, 480., 1.).unwrap();
    let pixels: Arc<[u8]> = [255; 8].into();
    for style in [Style::Library, Style::Pause] {
        let mut screen = Screen::new(&mut ui, view, style);
        let full = screen.body();
        screen.preview("Slot 1", Some((1, 2, pixels.clone())), "Empty");
        if style == Style::Pause {
            assert_eq!(screen.body(), full, "pause already has a narrow list");
        } else {
            assert!(screen.body().width < full.width);
        }
        screen.list(&mut ListState::default(), 1, |_| Row::new("Load", 1));
        let frame = screen.finish();
        let preview = frame
            .paint
            .iter()
            .find_map(|p| match p {
                Primitive::Image { bounds, image, .. } if Arc::ptr_eq(&image.pixels, &pixels) => {
                    Some(*bounds)
                }
                _ => None,
            })
            .unwrap();
        assert!((preview.height - 2. * preview.width).abs() <= 2.);
        let row = frame.targets[0].bounds;
        assert!(row.x + row.width < preview.x);
        assert_eq!(frame.hit_test(preview.x + 1., preview.y + 1.), None);
        assert_eq!(frame.hit_test(row.x + 1., row.y + 1.), Some(&1));
        assert_eq!(frame.confirm(), Some(&1));
    }
}

#[test]
fn game_preview_keeps_row_targets_fixed_with_portrait_art_or_no_media() {
    let mut ui = ui();
    for (w, h, stacked) in [
        (320, 240, false),
        (1280, 720, false),
        (720, 720, true),
        (360, 780, true),
    ] {
        let view = Viewport::new(w, h, 480., 1.25).unwrap();
        let mut previous = None;
        for image in [None, Some((1, 2, [255; 8].into()))] {
            let mut screen = Screen::new(&mut ui, view, Style::Library);
            screen.header(Header {
                title: "All Games",
                ..Default::default()
            });
            screen.footer("Filtered", []);
            let body = screen.body();
            screen.game_preview(GamePreview {
                title: "Mint Quest",
                image,
                ..Default::default()
            });
            let list = screen.body();
            if stacked {
                assert_eq!(list.width, body.width);
                assert!(list.y > body.y);
            } else {
                assert_eq!(list.y, body.y);
                assert!(list.width < body.width);
            }
            screen.list(&mut ListState::default(), 100, |i| Row::new("Game", i));
            let frame = screen.finish();
            let rows: Vec<_> = frame.targets.iter().map(|t| t.bounds).collect();
            assert!(!rows.is_empty());
            if let Some(before) = previous.replace(rows.clone()) {
                assert_eq!(before, rows);
                let art = frame
                    .paint
                    .iter()
                    .find_map(|p| match p {
                        crate::Primitive::Image { bounds, image, .. } if image.width == 1 => {
                            Some(*bounds)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!((art.height - 2. * art.width).abs() <= 2.);
                assert!(art.intersect(view.pixels(list)).is_none());
            }
        }
    }
}

#[test]
fn empty_slot_caption_fills_the_preview_without_reserving_a_second_target() {
    let mut ui = ui();
    let view = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut screen = Screen::<()>::new(&mut ui, view, Style::Library);
    screen.preview("", None, "Empty slot");
    let list = screen.body();
    let frame = screen.finish();
    assert!(frame.paint.iter().any(
        |p| matches!(p, crate::Primitive::Glyph { x, .. } if *x as f32 > list.x + list.width)
    ));
    assert!(frame.targets.is_empty());
}

#[test]
fn rolling_through_large_collections_only_builds_visible_rows() {
    let mut ui = ui();
    let mut cursor = ListState::new(90_000);
    for (width, height, zoom) in [
        (640, 480, 1.),
        (320, 320, 1.25),
        (1280, 450, 0.75),
        (360, 780, 1.),
    ] {
        let viewport = Viewport::new(width, height, 480., zoom).unwrap();
        let mut screen = Screen::new(&mut ui, viewport, Style::Library);
        screen.header(Header {
            title: "Library",
            ..Header::default()
        });
        screen.tabs(&["SNES", "GB", "GBA", "PS1", "PICO-8"], 2, |i| i);
        screen.footer("Example help", [Hint::new("B", "Back", 0)]);
        let body = screen.body();
        let mut built = vec![];
        screen.list(&mut cursor, 100_000, |i| {
            built.push(i);
            Row::new("Game", i).icon(Icon::Cartridge)
        });
        let frame = screen.finish();
        assert_eq!(built, cursor.visible().collect::<Vec<_>>());
        assert!(!built.is_empty() && built.len() < 40);
        let focused = cursor.selected().unwrap();
        assert_eq!(frame.confirm(), Some(&focused));
        let bounds = viewport.pixels(body);
        for t in &frame.targets {
            let (target, action) = (&t.bounds, &t.action);
            if built.contains(action) {
                assert_eq!(bounds.intersect(*target), Some(*target));
                assert_eq!(frame.hit_test(target.x + 1., target.y + 1.), Some(action));
            }
        }
        cursor.navigate(Navigation::PageDown);
    }
}

#[test]
fn sliding_focus_tracks_the_display_clock_but_confirmation_never_waits() {
    use std::time::{Duration, Instant};
    let mut ui = ui();
    let view = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut sample = |cursor: &mut ListState, now| {
        let mut screen = Screen::new(&mut ui, view, Style::Pause);
        screen.animate_at(now);
        screen.list(cursor, 6, |i| Row::new("Action", i));
        let active = screen.animation();
        let frame = screen.finish();
        let y = frame
            .paint
            .iter()
            .find_map(|p| match p {
                crate::Primitive::Rect { bounds, color, .. } if *color == MINT => Some(bounds.y),
                _ => None,
            })
            .unwrap();
        (frame.confirm().copied(), y, active)
    };
    let mut cursor = ListState::default();
    let start = Instant::now();
    let (_, top, idle) = sample(&mut cursor, start);
    assert!(idle.is_none());
    assert!(cursor.navigate_animated(Navigation::Down, true, start));
    let (focus, y, active) = sample(&mut cursor, start);
    assert_eq!((focus, y), (Some(1), top));
    let end = active.unwrap().end;
    let later = start + Duration::from_millis(20);
    let (_, mid, _) = sample(&mut cursor, later);
    let (_, bottom, idle) = sample(&mut cursor, end);
    assert!(top < mid && mid < bottom);
    assert!(idle.is_none());
    // Reverse while the first slide is still in flight.
    cursor.navigate_animated(Navigation::Up, false, later);
    let (focus, y, _) = sample(&mut cursor, later);
    assert_eq!((focus, y), (Some(0), mid));
    cursor.navigate_animated(Navigation::Up, true, later);
    assert_eq!(sample(&mut cursor, later).0, Some(5));
    assert!(sample(&mut cursor, later).2.is_none());
}

#[test]
fn scrolling_clips_edge_rows_keeps_pointer_geometry_and_never_walks_the_collection() {
    use std::time::{Duration, Instant};
    let mut ui = ui();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut sample = |cursor: &mut ListState, now| {
        let mut screen = Screen::new(&mut ui, viewport, Style::Library);
        screen.animate_at(now);
        let mut built = vec![];
        screen.list(cursor, 100_000, |i| {
            built.push(i);
            Row::new("Game", i)
        });
        (screen.finish(), built)
    };
    let mut cursor = ListState::new(90_000);
    let start = Instant::now();
    let (before, page) = sample(&mut cursor, start);
    let first = before.targets[0].bounds;
    let last = before.targets.last().unwrap().bounds;
    let bottom = last.y + last.height;
    assert!(cursor.navigate_animated(Navigation::Down, false, start));
    let (initial, _) = sample(&mut cursor, start);
    assert_eq!(initial.confirm(), Some(&90_001));
    assert_eq!(initial.hit_test(last.x + 2., bottom - 2.), Some(&90_000));
    let (moving, built) = sample(&mut cursor, start + Duration::from_millis(21));
    assert_eq!(built.len(), page.len() + 1);
    assert_eq!(moving.confirm(), Some(&90_001));
    assert_eq!(moving.hit_test(last.x + 2., bottom - 2.), Some(&90_001));
    assert_eq!(moving.hit_test(first.x + 2., first.y - 1.), None);
    assert_eq!(moving.hit_test(last.x + 2., bottom), None);
    let (settled, built) = sample(&mut cursor, start + Duration::from_secs(1));
    assert_eq!(built, cursor.visible().collect::<Vec<_>>());
    let end = settled.targets.last().unwrap();
    assert_eq!((end.bounds, end.action), (last, 90_001));
}

#[test]
fn taps_follow_the_same_scrolling_row_but_not_a_neighbor_with_the_same_action() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut ui = ui();
    for picker in [false, true] {
        let mut cursor = ListState::new(100);
        let mut sample = |cursor: &mut ListState, ms| {
            let view = Viewport::new(640, 480, 480., 1.).unwrap();
            let mut screen = Screen::new(&mut ui, view, Style::Settings);
            screen.animate_at(start + Duration::from_millis(ms));
            let row = |_| Row::new("Item", 1).steps(2, 2);
            if picker {
                screen.picker("Choice", cursor, 200, row, []);
            } else {
                screen.list(cursor, 200, row);
            }
            screen.finish()
        };
        let before = sample(&mut cursor, 0);
        assert!(cursor.navigate_animated(Navigation::Down, false, start));
        let initial = sample(&mut cursor, 0);
        let moving = sample(&mut cursor, 30);
        let later = sample(&mut cursor, 45);
        let settled = sample(&mut cursor, 120);
        // All rows deliberately share messages. The same on-screen slot
        // contains a different row after scrolling one step.
        let center = |r: Rect| r.x + r.width * 0.5;
        let left = before.targets[7].bounds;
        let right = before.targets[8].bounds;
        let y = left.y + left.height * 0.5;
        let press = moving.press(center(left), y).unwrap();
        assert_eq!(press.release(&settled, center(right), y), None);
        for t in &before.targets[6..9] {
            let (bounds, action) = (t.bounds, &t.action);
            let x = if *action == 1 {
                bounds.x + 5.
            } else {
                bounds.x + bounds.width * 0.5
            };
            let y = bounds.y + bounds.height * 0.5;
            assert_eq!(initial.press(x, y).unwrap().release(&settled, x, y), None);
            assert_eq!(moving.hit_test(x, y), Some(action));
            for end in [&later, &settled] {
                assert_eq!(
                    moving.press(x, y).unwrap().release(end, x, y),
                    Some(*action)
                );
            }
        }
    }
}

#[test]
fn tabs_with_spare_room_keep_intrinsic_widths_at_every_zoom() {
    let mut ui = ui();
    for (w, h) in [
        (320, 240),
        (720, 720),
        (720, 480),
        (1280, 800),
        (1920, 1080),
    ] {
        for percent in (75..=125).step_by(5) {
            let viewport = Viewport::new(w, h, 480., percent as f32 / 100.).unwrap();
            let mut screen = Screen::new(&mut ui, viewport, Style::Library);
            screen.tabs(&["GB", "WS", "PCE CD", "VB", "DC"], 2, |i| i);
            let frame = screen.finish();
            // The first two targets are the shoulders. Equalizing the cells
            // here can truncate the longer name despite ample spare space.
            let tabs = &frame.targets[2..];
            assert!(
                tabs[2].bounds.width > tabs[0].bounds.width,
                "{w}x{h} {percent}%"
            );
        }
    }
}

#[test]
fn tabs_space_intrinsic_labels_and_keep_shoulders_at_the_edges() {
    let mut ui = ui();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut screen = Screen::new(&mut ui, viewport, Style::Library);
    screen.header(Header {
        title: "Library",
        ..Header::default()
    });
    screen.tabs(&["SNES", "GB", "GBA", "PS1", "PICO-8"], 0, |i| i);
    let frame = screen.finish();
    // The same 4:3 container as Studio. Labels have equal gaps, not equal cells.
    for (x, index) in [
        (36., 4),
        (128., 0),
        (222., 1),
        (313., 2),
        (407., 3),
        (508., 4),
        (604., 1),
    ] {
        assert_eq!(frame.hit_test(x, 68.), Some(&index));
    }
    let snes = frame.targets.iter().find(|t| t.action == 0).unwrap().bounds;
    assert!((snes.x + snes.width * 0.5 - 128.).abs() < 2.);
}

#[cfg(feature = "software")]
#[test]
fn header_battery_uses_discrete_lucide_bars() {
    let mut ui = ui();
    let view = Viewport::new(640, 480, 480., 1.).unwrap();
    let mut renderer = crate::SoftwareRenderer::default();
    for (percent, bars) in [(0, 0), (10, 1), (50, 2), (84, 3), (100, 3)] {
        let mut screen = Screen::<()>::new(&mut ui, view, Style::Library);
        screen.header(Header {
            battery: Some(percent),
            ..Header::default()
        });
        let mut pixels = vec![0; 640 * 480];
        let frame = screen.finish();
        renderer.draw(&mut ui, &frame, &mut pixels, 640).unwrap();
        let row = &pixels[31 * 640 + 594..31 * 640 + 615];
        // Two sides of the outline and the terminal, plus separated bars.
        assert_eq!(
            row.split(|p| p >> 11 < 16)
                .filter(|s| !s.is_empty())
                .count(),
            3 + bars,
            "{percent}%"
        );
    }
}

#[test]
fn charging_keeps_the_header_body_and_menu_targets_fixed() {
    let mut ui = ui();
    let mut draw = |charging| {
        let mut screen = Screen::new(
            &mut ui,
            Viewport::new(320, 240, 480., 1.).unwrap(),
            Style::Library,
        );
        screen.header(Header {
            title: "Library",
            battery: Some(50),
            charging,
            status: "10:24",
            ..Header::default()
        });
        screen.list(&mut ListState::default(), 1, |_| Row::new("System", 1));
        screen.finish()
    };
    let battery = draw(false);
    let plugged = draw(true);
    assert_eq!(battery.targets, plugged.targets);
    assert!(plugged.paint.len() > battery.paint.len());
}
