use super::*;
use crate::Navigation;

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
    assert!(frame.targets.iter().any(|(_, action)| *action == 1));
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
        for (target, action) in &frame.targets {
            if built.contains(action) {
                assert_eq!(bounds.intersect(*target), Some(*target));
                assert_eq!(frame.hit_test(target.x + 1., target.y + 1.), Some(action));
            }
        }
        cursor.navigate(Navigation::PageDown);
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
        (46., 4),
        (135., 0),
        (226., 1),
        (313., 2),
        (402., 3),
        (500., 4),
        (594., 1),
    ] {
        assert_eq!(frame.hit_test(x, 114.), Some(&index));
    }
    let snes = frame
        .targets
        .iter()
        .find(|(_, index)| *index == 0)
        .unwrap()
        .0;
    assert!((snes.x + snes.width * 0.5 - 135.).abs() < 2.);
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
        let row = &pixels[37 * 640 + 583..37 * 640 + 604];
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
