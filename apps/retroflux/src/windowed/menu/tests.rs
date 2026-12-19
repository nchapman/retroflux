use super::*;
use crate::windowed::settings::{Frontend, Shortcuts, Video};
use KeyCode::*;
use retroflux_input::{Button, PLAYERS};
use retroflux_libretro::{CoreOption, CoreOptionCategory};
use retroflux_runtime::{PlaybackEvent, command_loop};
use retroflux_video::Scale;
use std::time::Instant;

fn option(key: &str, visible: bool) -> CoreOption {
    CoreOption {
        key: key.into(),
        description: format!("Video: {key}"),
        description_categorized: Some(key.into()),
        info: None,
        info_categorized: Some("An explanation".into()),
        category: Some("video".into()),
        values: vec!["zero".into(), "one".into()],
        labels: vec![None, Some("Enabled".into())],
        default: "zero".into(),
        value: "one".into(),
        visible,
    }
}

fn settings() -> Snapshot {
    Snapshot {
        disc: None,
        front: Frontend {
            video: Video {
                scale: Scale::Fit,
                scanlines: Some(false),
            },
            sound: Some(true),
            fast: 0,
            pads: [Button::ALL.map(Some); PLAYERS],
            shortcuts: Shortcuts::default(),
        },
        game: true,
        options: vec![option("hidden", false), option("color", true)],
        categories: vec![CoreOptionCategory {
            key: "video".into(),
            description: "Video".into(),
            info: None,
        }],
        descriptors: vec![],
    }
}

fn layout(menu: &mut Menu) {
    menu.layout(Viewport::new(320, 240, 480.0, 1.0).unwrap(), None);
}

fn enter(menu: &mut Menu, keys: &[KeyCode]) -> Option<Action> {
    let mut action = None;
    for key in keys {
        assert_eq!(action, None);
        action = menu.key(*key, false);
        layout(menu);
    }
    action
}

fn options() -> Menu {
    let mut menu = Menu::new("Test Game");
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[ArrowDown, ArrowDown, ArrowDown, Enter]);
    menu
}

#[test]
fn pause_actions_fit_on_one_screen_with_the_slot_preview() {
    let mut menu = Menu::new("Test Game");
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[ArrowDown]);
    assert!(menu.selecting_slot());
    assert_eq!(menu.panel.cursor.visible(), 0..menu.panel.rows.len());
}

#[test]
fn nested_picker_keeps_parent_selection_and_returns_the_raw_core_value() {
    let mut menu = options();
    assert_eq!(
        menu.panel
            .rows
            .iter()
            .map(|r| r.label.as_str())
            .collect::<Vec<_>>(),
        [
            "Frontend",
            "Emulator",
            "Controls",
            "Shortcuts",
            "Save Changes"
        ]
    );
    enter(&mut menu, &[ArrowDown, Enter, Enter]);
    assert_eq!(menu.panel.rows.len(), 1);
    let choice = menu.panel.selected().unwrap();
    assert_eq!(choice.label, "color");
    assert_eq!(choice.value, "Enabled");
    assert_eq!(choice.help, "An explanation");
    enter(&mut menu, &[Enter]);
    assert_eq!(menu.panel.selected().unwrap().label, "Enabled");
    assert_eq!(
        enter(&mut menu, &[ArrowUp, Enter]),
        Some(Action::Edit(Edit::Set(
            Field::Core("color".into()),
            "zero".into()
        )))
    );
    let mut changed = settings();
    changed.options[0].visible = true;
    menu.update(Arc::new(changed));
    layout(&mut menu);
    assert_eq!(menu.panel.selected().unwrap().label, "color");
    enter(&mut menu, &[Backspace, Backspace]);
    assert_eq!(menu.panel.selected().unwrap().label, "Emulator");
    enter(&mut menu, &[Backspace]);
    assert_eq!(menu.panel.name, "Test Game");
    assert_eq!(enter(&mut menu, &[Backspace]), Some(Action::Resume));
}

#[test]
fn uncategorized_and_empty_cores_have_a_safe_return_path() {
    let mut snapshot = settings();
    snapshot.categories.clear();
    let rows = pages::rows(&Page::Emulator, Some(&snapshot), 0);
    assert_eq!(rows[0].label, "Video: color");
    snapshot.options.clear();
    let mut menu = options();
    menu.update(Arc::new(snapshot));
    enter(&mut menu, &[ArrowDown, Enter, Enter]);
    assert_eq!(menu.panel.selected().unwrap().label, "No options");
    assert_eq!(enter(&mut menu, &[F1]), Some(Action::Resume));
}

#[test]
fn adjust_and_clear_bindings_without_changing_the_navigation_buttons() {
    let mut menu = options();
    assert_eq!(
        enter(&mut menu, &[Enter, ArrowRight]),
        Some(Action::Edit(Edit::Set(Field::Scale, "Integer".into())))
    );
    enter(
        &mut menu,
        &[Backspace, ArrowDown, ArrowDown, Enter, ArrowRight],
    );
    assert_eq!(menu.panel.cursor.visible(), 0..8);
    enter(&mut menu, &[PageDown, ArrowUp, ArrowUp]);
    assert_eq!(menu.panel.selected().unwrap().label, "B");
    assert_eq!(
        enter(&mut menu, &[KeyX]),
        Some(Action::Edit(Edit::Set(
            Field::Pad(1, Button::B),
            "None".into()
        )))
    );
    enter(&mut menu, &[Backspace, ArrowDown, Enter, ArrowDown]);
    assert_eq!(
        enter(&mut menu, &[ArrowRight]),
        Some(Action::Edit(Edit::Set(Field::Shortcut(0), "B".into())))
    );
}

#[test]
fn wrap_on_press_stop_on_hold_and_confirm_destructive_actions() {
    let mut menu = options();
    menu.key(ArrowUp, true);
    assert_eq!(menu.panel.selected().unwrap().label, "Frontend");
    enter(&mut menu, &[ArrowUp, Enter]);
    assert_eq!(
        enter(&mut menu, &[Enter]),
        Some(Action::Edit(Edit::Save { game: true }))
    );
    enter(&mut menu, &[ArrowUp, Enter, Backspace]);
    assert_eq!(menu.panel.selected().unwrap().label, "Restore Defaults");
    assert_eq!(
        enter(&mut menu, &[Enter, Enter]),
        Some(Action::Edit(Edit::Restore))
    );
    assert_eq!(
        enter(&mut menu, &[Backspace, Backspace, ArrowDown, Enter, Enter]),
        Some(Action::Reset)
    );
}

#[test]
fn preview_states_keep_all_six_actions_visible_at_compact_widths() {
    let mut menu = Menu::new("Test Game");
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[ArrowDown, ArrowDown]);
    menu.slot.number = 9;
    for preview in [
        Preview::Pending,
        Preview::Empty,
        Preview::Legacy,
        Preview::Unavailable,
        Preview::Image(1, 2, vec![255; 8].into()),
    ] {
        menu.slot.preview = preview;
        for width in [120, 220, 320] {
            menu.layout(Viewport::new(width, 240, 480.0, 1.0).unwrap(), None);
            assert!(menu.selecting_slot());
            assert_eq!(menu.panel.cursor.visible(), 0..6);
        }
    }
}

#[test]
fn disc_switch_requires_an_explicit_pick_and_reflects_the_core_not_the_request() {
    let mut menu = options();
    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(0),
        count: 1,
    });
    menu.update(Arc::new(snapshot));
    assert!(!menu.panel.rows.iter().any(|r| r.label == "Disc"));

    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(1),
        count: 3,
    });
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    assert_eq!(enter(&mut menu, &[End, ArrowUp, ArrowRight, KeyX]), None);
    let row = menu.panel.selected().unwrap();
    assert_eq!((&*row.label, &*row.value), ("Disc", "2 of 3"));
    // Two queued accepts before the first picker draw must not select disc 1.
    assert_eq!(menu.key(Enter, false), None);
    assert_eq!(menu.key(Enter, false), None);
    layout(&mut menu);
    assert_eq!(menu.panel.cursor.selected(), Some(1));
    assert_eq!(menu.key(Enter, true), None);
    assert_eq!(enter(&mut menu, &[ArrowDown, Backspace]), None);
    assert_eq!(
        enter(&mut menu, &[Enter, ArrowDown, Enter]),
        Some(Action::ChangeDisc(2))
    );
    assert_eq!(menu.panel.selected().unwrap().value, "2 of 3");
    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(2),
        count: 3,
    });
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    assert_eq!(menu.panel.selected().unwrap().value, "3 of 3");
    enter(&mut menu, &[Enter]);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    assert!(menu.panel.page == Page::Options);
    assert!(!menu.panel.rows.iter().any(|r| r.label == "Disc"));
}

#[test]
fn disc_picker_can_retry_without_a_current_disc() {
    for count in [1, u32::MAX] {
        let mut menu = options();
        let mut snapshot = settings();
        snapshot.disc = Some(DiscStatus {
            current: None,
            count,
        });
        menu.update(Arc::new(snapshot));
        layout(&mut menu);
        enter(&mut menu, &[End, ArrowUp]);
        assert_eq!(
            menu.panel.selected().unwrap().value,
            format!("None of {count}")
        );
        assert_eq!(menu.key(Enter, false), None);
        assert_eq!(menu.key(Enter, false), None);
        layout(&mut menu);
        assert_eq!(menu.panel.cursor.selected(), Some(0));
        assert!(menu.panel.cursor.visible().len() < 12);
        assert_eq!(menu.key(Enter, true), None);
        assert_eq!(enter(&mut menu, &[Backspace]), None);
        for _ in 0..2 {
            assert_eq!(
                enter(&mut menu, &[Enter, Enter]),
                Some(Action::ChangeDisc(0))
            );
            // A refused close refreshes the menu with the tray still open.
            let mut snapshot = settings();
            snapshot.disc = Some(DiscStatus {
                current: None,
                count,
            });
            menu.update(Arc::new(snapshot));
            layout(&mut menu);
        }
    }
}

#[test]
fn disc_picker_pages_large_counts_without_allocating_a_row_per_disc() {
    let mut menu = options();
    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(0),
        count: u32::MAX,
    });
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    enter(&mut menu, &[End, ArrowUp, Enter, End]);
    assert!(menu.panel.cursor.visible().len() < 12);
    assert_eq!(
        enter(&mut menu, &[Enter]),
        Some(Action::ChangeDisc(u32::MAX - 1))
    );
}

#[test]
fn slot_commands_invalidate_stale_previews_and_reset_requires_confirmation() {
    let mut menu = Menu::new("Test Game");
    let snapshot = Arc::new(settings());
    menu.update(snapshot.clone());
    layout(&mut menu);
    let (control, events) = command_loop();
    let next = || events.wait(Some(Instant::now())).unwrap();
    for (key, expected) in [
        (ArrowDown, Some(Command::Preview)),
        (ArrowLeft, Some(Command::Slot(false))),
        (ArrowRight, Some(Command::Slot(true))),
        (Enter, Some(Command::Save)),
        (ArrowDown, None),
        (Space, Some(Command::Load)),
        (End, None),
        (Enter, Some(Command::Quit)),
        (Home, None),
        (ArrowDown, Some(Command::Preview)),
    ] {
        menu.slot.preview = Preview::Legacy;
        assert!(!menu.dispatch(key, false, &control));
        assert_eq!(
            matches!(menu.slot.preview, Preview::Pending),
            matches!(expected, Some(Command::Slot(_) | Command::Preview))
        );
        assert_eq!(
            next(),
            expected.map_or(PlaybackEvent::Due, PlaybackEvent::Command)
        );
        menu.update(snapshot.clone());
        menu.layout(
            Viewport::new(640, 480, 480.0, 1.0).unwrap(),
            Some("Saved state 0"),
        );
    }
    enter(&mut menu, &[End, ArrowUp]);
    assert!(!menu.dispatch(Enter, false, &control));
    assert_eq!(next(), PlaybackEvent::Due);
    assert!(menu.dispatch(Enter, false, &control));
    assert_eq!(next(), PlaybackEvent::Command(Command::Reset));
    assert_eq!(next(), PlaybackEvent::Due);
}

#[test]
fn held_adjustment_stops_at_both_ends_and_dispatches_raw_values() {
    let (control, events) = command_loop();
    let mut menu = options();
    enter(&mut menu, &[Enter, End]);
    for (ratio, key, repeat, expected) in [
        (0, ArrowLeft, true, None),
        (0, ArrowLeft, false, Some("8")),
        (8, ArrowRight, true, None),
        (8, ArrowLeft, true, Some("4")),
        (4, ArrowRight, true, Some("8")),
        (8, ArrowRight, false, Some("0")),
    ] {
        let mut snapshot = settings();
        snapshot.front.fast = ratio;
        menu.update(Arc::new(snapshot));
        layout(&mut menu);
        assert!(!menu.dispatch(key, repeat, &control));
        assert_eq!(
            events.wait(Some(Instant::now())),
            Some(
                expected.map_or(PlaybackEvent::Due, |v| PlaybackEvent::Command(
                    Command::Edit(Edit::Set(Field::Fast, v.into()))
                ))
            )
        );
    }
    assert!(menu.dispatch(F1, false, &control));
    assert_eq!(events.wait(Some(Instant::now())), Some(PlaybackEvent::Due));
}

#[test]
fn paging_the_disc_picker_sends_the_selected_index_without_resuming() {
    let mut menu = options();
    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(0),
        count: 32,
    });
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    enter(&mut menu, &[End, ArrowUp, Enter, End, PageUp]);
    let index = menu.panel.cursor.selected().unwrap();
    assert!((1..31).contains(&index));
    let (control, events) = command_loop();
    assert!(!menu.dispatch(Enter, false, &control));
    assert_eq!(
        events.wait(Some(Instant::now())),
        Some(PlaybackEvent::Command(Command::ChangeDisc(index as u32)))
    );
    assert_eq!(menu.panel.selected().unwrap().value, "1 of 32");
}
