use super::*;
use crate::settings::{CoreOption, CoreOptionCategory, Frontend};
use Key::*;
use retroflux_input::Button;
use retroflux_video::Scale;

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
        geometry: Some(retroflux_core::Geometry {
            width: 256,
            height: 224,
            aspect_ratio: Some(4. / 3.),
        }),
        front: Frontend::default(),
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

fn enter(menu: &mut Menu, keys: &[Key]) -> Option<Action> {
    let mut action = None;
    for key in keys {
        assert_eq!(action, None);
        action = menu
            .input(Hit::Key(*key), false)
            .filter(|a| *a != Action::Preview);
        layout(menu);
    }
    action
}

fn options() -> Menu {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[Down, Down, Down, Accept]);
    menu
}

#[test]
fn frontend_offers_scaling_sound_and_speed_on_every_host() {
    let settings = settings();
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let rows = pages::rows(
            &Page::Frontend,
            Some(&settings),
            0,
            platform.capabilities(),
            None,
        );
        assert_eq!(
            rows.iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["Screen Scaling", "Aspect Ratio", "Sound", "Fast Forward"]
        );
    }
}

#[test]
fn scaling_and_aspect_have_separate_pickers_and_keep_the_shape_when_locked() {
    let mut menu = options();
    let mut snapshot = settings();
    let Target::Choose(scale) = &menu.panel.rows[0].target else {
        panic!()
    };
    assert_eq!(
        scale
            .values
            .iter()
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>(),
        ["Fit", "Native", "Integer", "Cropped", "Fullscreen"]
    );
    assert_eq!(menu.panel.rows[1].value, "Core (4:3)");
    assert_eq!(
        enter(&mut menu, &[Down, Accept, Down, Accept]),
        Some(Action::Edit(Edit::Set(Field::Aspect, "Base".into())))
    );
    snapshot.front.set(Field::Aspect, "Base");
    assert_eq!(snapshot.front.video.scale, Scale::FitBase);
    for (i, expected, aspect) in [
        (1, Scale::Native, "Pixel grid"),
        (2, Scale::Integer, "Pixel grid"),
        (4, Scale::Fullscreen, "Screen"),
        (3, Scale::CroppedBase, "Base grid (8:7)"),
        (0, Scale::FitBase, "Base grid (8:7)"),
    ] {
        let Target::Choose(choice) = &menu.panel.rows[0].target else {
            panic!()
        };
        let Action::Edit(Edit::Set(Field::Scale, value)) = choice.set(i) else {
            panic!()
        };
        snapshot.front.set(Field::Scale, &value);
        assert_eq!(snapshot.front.video.scale, expected);
        let mut next = settings();
        next.front = snapshot.front.clone();
        menu.update(Arc::new(next));
        layout(&mut menu);
        let row = menu.panel.selected().unwrap();
        assert_eq!(row.value, aspect);
        if matches!(expected, Scale::Native | Scale::Integer | Scale::Fullscreen) {
            assert!(!row.help.is_empty());
            assert_eq!(enter(&mut menu, &[Accept, Clear, Right]), None);
            assert!(menu.picker.is_none());
        }
    }
}

#[test]
fn geometry_refresh_hides_redundant_choices_and_restores_the_base_grid() {
    let mut menu = options();
    enter(&mut menu, &[Down, Accept]);
    for (width, aspect, value) in [
        (256, None, "8:7"),
        (298, Some(4. / 3.), "149:112"),
        (320, Some(4. / 3.), "Base grid (10:7)"),
    ] {
        let mut next = settings();
        next.front.set(Field::Aspect, "Base");
        let g = next.geometry.as_mut().unwrap();
        g.width = width;
        g.aspect_ratio = aspect;
        menu.update(Arc::new(next));
        layout(&mut menu);
        assert!(menu.picker.is_none());
        let row = menu.panel.selected().unwrap();
        assert_eq!(row.value, value);
        assert_eq!(matches!(row.target, Target::Choose(_)), width == 320);
    }
}

#[test]
fn old_integer_is_named_whole_rows_until_the_player_switches() {
    let mut snapshot = settings();
    snapshot
        .front
        .load(&[("scale".into(), "Integer".into())].into());
    let mut menu = options();
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    assert_eq!(menu.panel.rows[0].value, "Whole rows");
    assert!(matches!(menu.panel.rows[1].target, Target::Empty));
    assert_eq!(
        enter(&mut menu, &[Clear]),
        Some(Action::Edit(Edit::Set(Field::Scale, "Fit".into())))
    );
}

#[test]
fn pause_actions_fit_on_one_screen_with_the_slot_preview() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[Down]);
    assert!(menu.selecting_slot());
    assert_eq!(menu.panel.cursor.visible(), 0..menu.panel.rows.len());
}

#[test]
fn picker_owns_input_until_cancel_restores_the_parent() {
    let mut menu = options();
    let tab = point(&menu, Hit::Tab(1));
    let clear = point(&menu, Hit::Key(Clear));
    let parent = menu.panel.cursor.selected();
    enter(&mut menu, &[Accept, Down]);
    let frame = menu.frame.as_ref().unwrap();
    for (x, y) in [tab, clear] {
        assert_eq!(frame.hit_test(x, y), None);
    }
    assert_eq!(
        frame.confirm(),
        Some(&Hit::Row(menu.picker.as_ref().unwrap().selected().unwrap()))
    );
    assert_eq!(tap(&mut menu, Hit::Key(Back)), (false, vec![]));
    assert_eq!(menu.panel.cursor.selected(), parent);
    assert_eq!(point(&menu, Hit::Tab(1)), tab);
    assert_eq!(point(&menu, Hit::Key(Clear)), clear);
}

#[test]
fn nested_picker_keeps_parent_selection_and_returns_the_raw_core_value() {
    let mut menu = options();
    assert!(menu.panel.page == Page::Frontend);
    enter(&mut menu, &[PageDown, Accept]);
    assert_eq!(menu.panel.rows.len(), 1);
    let choice = menu.panel.selected().unwrap();
    assert_eq!(choice.label, "color");
    assert_eq!(choice.value, "Enabled");
    assert_eq!(choice.help, "An explanation");
    enter(&mut menu, &[Accept]);
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(1));
    enter(&mut menu, &[Left, Back]);
    assert_eq!(menu.panel.selected().unwrap().value, "Enabled");
    enter(&mut menu, &[Accept]);
    assert_eq!(
        enter(&mut menu, &[Up, Accept]),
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
    enter(&mut menu, &[Back]);
    assert_eq!(menu.panel.selected().unwrap().label, "Video");
    enter(&mut menu, &[Back]);
    assert_eq!(menu.panel.name, "Test Game");
    assert_eq!(enter(&mut menu, &[Back]), Some(Action::Resume));
}

#[test]
fn a_refresh_clamps_the_picker_and_dismisses_it_when_its_setting_disappears() {
    let mut menu = options();
    enter(&mut menu, &[PageDown, Accept, Accept]);
    assert_eq!(menu.frame.as_ref().unwrap().confirm(), Some(&Hit::Row(1)));
    let mut changed = settings();
    changed.options[1].values.truncate(1);
    changed.options[1].value = "zero".into();
    menu.update(Arc::new(changed));
    layout(&mut menu);
    assert_eq!(menu.frame.as_ref().unwrap().confirm(), Some(&Hit::Row(0)));
    let mut changed = settings();
    changed.options[1].visible = false;
    menu.update(Arc::new(changed));
    layout(&mut menu);
    assert!(menu.picker.is_none());
    assert!(menu.panel.page == Page::Emulator);
    assert_eq!(menu.panel.selected().unwrap().label, "No options");
}

#[test]
fn uncategorized_and_empty_cores_have_a_safe_return_path() {
    let mut snapshot = settings();
    snapshot.categories.clear();
    let rows = pages::rows(
        &Page::Emulator,
        Some(&snapshot),
        0,
        Platform::Desktop.capabilities(),
        None,
    );
    assert_eq!(rows[0].label, "Video: color");
    snapshot.options.clear();
    let mut menu = options();
    menu.update(Arc::new(snapshot));
    enter(&mut menu, &[PageDown, Accept]);
    assert_eq!(menu.panel.selected().unwrap().label, "No options");
    assert_eq!(enter(&mut menu, &[Toggle]), Some(Action::Resume));
}

#[test]
fn adjust_and_clear_bindings_without_changing_the_navigation_buttons() {
    let mut menu = options();
    assert_eq!(
        enter(&mut menu, &[Right]),
        Some(Action::Edit(Edit::Set(Field::Scale, "Native".into())))
    );
    enter(&mut menu, &[PageDown, PageDown, Right]);
    enter(&mut menu, &[Down; 6]);
    assert_eq!(menu.panel.selected().unwrap().label, "Button B");
    assert_eq!(
        enter(&mut menu, &[Clear]),
        Some(Action::Edit(Edit::Set(
            Field::Pad(1, Button::B),
            "None".into()
        )))
    );
    enter(&mut menu, &[PageDown, Down]);
    assert_eq!(
        enter(&mut menu, &[Right]),
        Some(Action::Edit(Edit::Set(Field::Shortcut(0), "B".into())))
    );
}

#[test]
fn wrap_on_press_stop_on_hold_and_confirm_destructive_actions() {
    let mut menu = options();
    menu.input(Hit::Key(Up), true);
    assert_eq!(menu.panel.selected().unwrap().label, "Screen Scaling");
    enter(&mut menu, &[PageUp]);
    assert_eq!(
        enter(&mut menu, &[Accept]),
        Some(Action::Edit(Edit::Save { game: true }))
    );
    enter(&mut menu, &[Up, Accept, Back]);
    assert_eq!(menu.panel.selected().unwrap().label, "Restore Defaults");
    assert_eq!(
        enter(&mut menu, &[Accept, Accept]),
        Some(Action::Edit(Edit::Restore))
    );
    assert_eq!(
        enter(&mut menu, &[Back, Down, Accept, Accept]),
        Some(Action::Reset)
    );
}

#[test]
fn undo_is_offered_only_while_there_is_something_to_undo() {
    use crate::Undo;

    let mut menu = Menu::new("Test Game", Platform::Desktop);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[Down, Down]);
    let selected = |menu: &Menu| menu.panel.selected().unwrap().label.to_string();
    assert_eq!(selected(&menu), "Load State");
    menu.apply_snapshot(None, Some(Undo::Save));
    layout(&mut menu);
    assert_eq!(selected(&menu), "Load State");
    enter(&mut menu, &[Down]);
    assert_eq!(selected(&menu), "Undo Save State");
    assert_eq!(enter(&mut menu, &[Accept]), Some(Action::Undo));
    // Another page keeps its rows when a command finishes.
    enter(&mut menu, &[Down, Accept]);
    let rows = menu.panel.rows.len();
    menu.apply_snapshot(None, None);
    layout(&mut menu);
    assert_eq!(menu.panel.rows.len(), rows);
    enter(&mut menu, &[Back]);
    assert_eq!(selected(&menu), "Game Settings");
    assert!(!menu.panel.rows.iter().any(|r| r.label.contains("Undo")));
}

#[test]
fn preview_states_keep_all_actions_visible_at_compact_widths() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    enter(&mut menu, &[Down, Down]);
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
            assert_eq!(menu.panel.cursor.visible(), 0..menu.panel.rows.len());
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
    enter(&mut menu, &[PageDown]);
    assert!(!menu.panel.rows.iter().any(|r| r.label == "Disc"));

    let mut snapshot = settings();
    snapshot.disc = Some(DiscStatus {
        current: Some(1),
        count: 3,
    });
    menu.update(Arc::new(snapshot));
    layout(&mut menu);
    assert_eq!(enter(&mut menu, &[Last, Right, Clear]), None);
    let row = menu.panel.selected().unwrap();
    assert_eq!((&*row.label, &*row.value), ("Disc", "2 of 3"));
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(2));
    enter(&mut menu, &[Back]);
    // Two queued accepts before the first picker draw must not select disc 1.
    assert_eq!(menu.input(Hit::Key(Accept), false), None);
    assert_eq!(menu.input(Hit::Key(Accept), false), None);
    layout(&mut menu);
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(1));
    assert_eq!(menu.input(Hit::Key(Accept), true), None);
    assert_eq!(enter(&mut menu, &[Down, Back]), None);
    assert_eq!(
        enter(&mut menu, &[Accept, Down, Accept]),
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
    enter(&mut menu, &[Accept]);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    assert!(menu.panel.page == Page::Emulator);
    assert!(menu.picker.is_none());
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
        enter(&mut menu, &[PageDown, Last]);
        assert_eq!(
            menu.panel.selected().unwrap().value,
            format!("None of {count}")
        );
        assert_eq!(menu.input(Hit::Key(Accept), false), None);
        assert_eq!(menu.input(Hit::Key(Accept), false), None);
        layout(&mut menu);
        assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(0));
        assert!(menu.picker.as_ref().unwrap().visible().len() < 12);
        assert_eq!(menu.input(Hit::Key(Accept), true), None);
        assert_eq!(enter(&mut menu, &[Back]), None);
        for _ in 0..2 {
            assert_eq!(
                enter(&mut menu, &[Accept, Accept]),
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
    enter(&mut menu, &[PageDown, Last, Accept, Last]);
    assert!(menu.picker.as_ref().unwrap().visible().len() < 12);
    let last = u32::MAX - 1;
    assert_eq!(
        menu.frame.as_ref().unwrap().confirm(),
        Some(&Hit::Row(last as usize))
    );
    assert_eq!(
        tap(&mut menu, Hit::Row(last as usize)),
        (false, vec![Command::ChangeDisc(last)])
    );
}

#[test]
fn slot_commands_invalidate_stale_previews_and_reset_requires_confirmation() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    let snapshot = Arc::new(settings());
    menu.update(snapshot.clone());
    layout(&mut menu);
    let mut commands = Vec::new();
    for (key, expected) in [
        (Down, Some(Command::Preview)),
        (Accept, Some(Command::Save)),
        (Down, None),
        (Last, None),
        (Accept, Some(Command::Quit)),
        (First, None),
        (Down, Some(Command::Preview)),
    ] {
        menu.slot.preview = Preview::Legacy;
        assert!(!menu.dispatch(key, false, |c| commands.push(c)));
        assert_eq!(
            matches!(menu.slot.preview, Preview::Pending),
            matches!(expected, Some(Command::Preview))
        );
        assert_eq!(commands, expected.as_slice());
        commands.clear();
        menu.update(snapshot.clone());
        menu.layout(
            Viewport::new(640, 480, 480.0, 1.0).unwrap(),
            Some("Saved state 0"),
        );
    }
    enter(&mut menu, &[Last, Up]);
    assert!(!menu.dispatch(Accept, false, |c| commands.push(c)));
    assert!(commands.is_empty());
    assert!(!menu.dispatch(Accept, false, |c| commands.push(c)));
    assert!(matches!(commands.as_slice(), [Command::ResetFromMenu(_)]));
}

#[test]
fn sound_is_a_switch_but_scaling_opens_a_picker() {
    let mut menu = options();
    enter(&mut menu, &[Accept]);
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(0));
    enter(&mut menu, &[Back, Down, Down]);
    for key in [Accept, Left, Right] {
        assert_eq!(
            enter(&mut menu, &[key]),
            Some(Action::Edit(Edit::Set(Field::Sound, "false".into())))
        );
        assert!(menu.picker.is_none());
    }
    assert_eq!(menu.input(Hit::Key(Right), true), None);
}

#[test]
fn reset_confirmation_owns_input_and_cancel_keeps_the_selected_action() {
    let mut menu = options();
    enter(&mut menu, &[Back, Last, Up]);
    let (x, y) = point(&menu, Hit::Row(0));
    enter(&mut menu, &[Accept, Up, First, PageDown]);
    assert_eq!(menu.confirming, Some(Action::Reset));
    let frame = menu.frame.as_ref().unwrap();
    assert_eq!(frame.hit_test(x, y), None, "Resume must not be tappable");
    assert!(matches!(frame.confirm(), Some(Hit::Key(Back | Accept))));
    assert_eq!(menu.input(Hit::Key(Accept), true), None);
    assert!(menu.frame.is_none());
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Key(Back)), (false, vec![]));
    assert_eq!(menu.panel.selected().unwrap().label, "Reset");
}

#[test]
fn tapping_quit_stops_without_confirmation_or_resume() {
    let mut menu = options();
    enter(&mut menu, &[Back]);
    assert_eq!(tap(&mut menu, Hit::Row(5)), (false, vec![Command::Quit]));
}

#[test]
fn player_picker_cancels_or_updates_only_the_mapping_view() {
    let mut menu = options();
    enter(&mut menu, &[PageDown, PageDown, Accept, Right, Back]);
    assert_eq!(menu.player, 0);
    assert_eq!(enter(&mut menu, &[Accept, Down, Accept]), None);
    assert_eq!(menu.player, 1);
    assert_eq!(menu.panel.selected().unwrap().value, "2");
}

#[test]
fn held_adjustment_stops_at_both_ends_and_dispatches_raw_values() {
    let mut commands = Vec::new();
    let mut menu = options();
    enter(&mut menu, &[Last]);
    for (ratio, key, repeat, expected) in [
        (0, Left, true, None),
        (0, Left, false, Some("8")),
        (8, Right, true, None),
        (8, Left, true, Some("4")),
        (4, Right, true, Some("8")),
        (8, Right, false, Some("0")),
    ] {
        let mut snapshot = settings();
        snapshot.front.fast = ratio;
        menu.update(Arc::new(snapshot));
        layout(&mut menu);
        assert!(!menu.dispatch(key, repeat, |c| commands.push(c)));
        let expected = expected.map(|v| Command::Edit(Edit::Set(Field::Fast, v.into())));
        assert_eq!(commands, expected.as_slice());
        commands.clear();
    }
    assert!(menu.dispatch(Toggle, false, |c| commands.push(c)));
    assert!(commands.is_empty());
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
    enter(&mut menu, &[PageDown, Last, Accept, Last, PageUp]);
    let index = menu.picker.as_ref().unwrap().selected().unwrap();
    assert!((1..31).contains(&index));
    let mut commands = Vec::new();
    assert!(!menu.dispatch(Accept, false, |c| commands.push(c)));
    assert_eq!(commands, [Command::ChangeDisc(index as u32)]);
    assert_eq!(menu.panel.selected().unwrap().value, "1 of 32");
}

// Find actual physical targets without pinning glyph widths or row offsets.
fn point(menu: &Menu, hit: Hit) -> (f32, f32) {
    let frame = menu.frame.as_ref().unwrap();
    for y in (0..240).step_by(3) {
        for x in (0..320).step_by(3) {
            if frame.hit_test(x as f32, y as f32) == Some(&hit) {
                return (x as f32, y as f32);
            }
        }
    }
    panic!("missing {hit:?}");
}

fn tap(menu: &mut Menu, hit: Hit) -> (bool, Vec<Command>) {
    let (x, y) = point(menu, hit);
    assert!(!menu.pointer(true, x, y, |_| panic!("command before release")));
    let mut commands = Vec::new();
    let resume = menu.pointer(false, x, y, |c| commands.push(c));
    layout(menu);
    (resume, commands)
}

#[test]
fn tapping_a_value_arrow_steps_that_row_without_opening_its_picker() {
    let mut menu = options();
    let fast = menu
        .panel
        .rows
        .iter()
        .position(|row| row.label == "Fast Forward")
        .unwrap();
    assert_eq!(
        tap(&mut menu, Hit::Step(fast, Right)),
        (
            false,
            vec![Command::Edit(Edit::Set(Field::Fast, "2".into()))]
        )
    );
    assert_eq!(
        menu.frame.as_ref().unwrap().confirm(),
        Some(&Hit::Row(fast))
    );
    assert!(menu.picker.is_none());
}

#[test]
fn tapping_a_slot_previews_before_saving_and_changing_slots() {
    let mut menu = Menu::new("Test Game", Platform::Android);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Row(1)), (false, vec![Command::Preview]));
    for key in [Right, Left] {
        menu.slot.preview = Preview::Legacy;
        select_slot(&mut menu, Hit::Key(key), u8::from(key == Right));
        assert!(matches!(menu.slot.preview, Preview::Pending));
    }
    assert_eq!(tap(&mut menu, Hit::Row(1)), (false, vec![Command::Save]));
    assert_eq!(tap(&mut menu, Hit::Row(2)), (false, vec![]));
    let (resume, commands) = tap(&mut menu, Hit::Row(2));
    assert!(!resume);
    assert!(matches!(commands.as_slice(), [Command::LoadFromMenu(_)]));
    assert_eq!(tap(&mut menu, Hit::Key(Back)), (true, vec![]));
}

#[test]
fn only_the_latest_load_can_resume_and_quit_cancels_it() {
    let mut menu = options();
    enter(&mut menu, &[Back, Up]);
    let mut load = || {
        let (false, commands) = tap(&mut menu, Hit::Row(2)) else {
            panic!("resumed before the load completed");
        };
        let [Command::LoadFromMenu(request)] = commands[..] else {
            panic!("expected a load request");
        };
        request
    };
    let first = load();
    let second = load();
    assert!(!menu.finish_request(first, true));
    assert_eq!(tap(&mut menu, Hit::Row(5)), (false, vec![Command::Quit]));
    assert!(!menu.finish_request(second, true));
}

#[test]
fn pause_menu_offers_player_actions_on_every_host() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let mut menu = Menu::new("Test Game", platform);
        menu.update(Arc::new(settings()));
        let labels: Vec<_> = menu
            .panel
            .rows
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "Resume",
                "Save State",
                "Load State",
                "Game Settings",
                "Reset",
                "Quit Game"
            ]
        );
    }
}

#[test]
fn touch_reset_requires_confirmation_and_ignores_cancelled_presses() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Row(4)), (false, vec![]));
    assert_eq!(menu.confirming, Some(Action::Reset));
    let (x, y) = point(&menu, Hit::Key(Accept));
    assert!(!menu.pointer(true, x, y, |_| panic!()));
    menu.cancel_pointer();
    assert!(!menu.pointer(false, x, y, |_| panic!()));
    assert_eq!(tap(&mut menu, Hit::Key(Back)), (false, vec![]));
    assert!(menu.confirming.is_none());
    assert_eq!(tap(&mut menu, Hit::Row(4)), (false, vec![]));
    let (resume, commands) = tap(&mut menu, Hit::Key(Accept));
    assert!(!resume);
    let [Command::ResetFromMenu(request)] = commands[..] else {
        panic!("expected a reset request");
    };
    assert!(menu.finish_request(request, true));
}

#[test]
fn touch_can_page_through_bindings_and_pick_an_offscreen_value() {
    let mut menu = Menu::new("Test Game", Platform::Android);
    menu.update(Arc::new(settings()));
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Row(3)), (false, vec![])); // Game Settings
    assert_eq!(tap(&mut menu, Hit::Tab(3)), (false, vec![])); // Shortcuts
    assert!(menu.panel.rows[0].help.contains("Android Back"));
    assert_eq!(tap(&mut menu, Hit::Tab(2)), (false, vec![]));
    while !menu.panel.cursor.visible().contains(&12) {
        let visible = menu.panel.cursor.visible();
        let (x, y) = point(&menu, Hit::Row(visible.end - 1));
        assert!(!menu.pointer(true, x, y, |_| panic!()));
        assert!(!menu.pointer(false, x, y - 100.0, |_| panic!()));
        layout(&mut menu);
        assert!(menu.panel.cursor.visible().start > visible.start);
    }
    assert_eq!(tap(&mut menu, Hit::Row(12)), (false, vec![]));
    while menu.picker.as_ref().unwrap().visible().start > 0 {
        let start = menu.picker.as_ref().unwrap().visible().start;
        let (x, y) = point(&menu, Hit::Row(start));
        assert!(!menu.pointer(true, x, y, |_| panic!()));
        assert!(!menu.pointer(false, x, y + 100.0, |_| panic!()));
        layout(&mut menu);
        assert!(menu.picker.as_ref().unwrap().visible().start < start);
    }
    assert_eq!(
        tap(&mut menu, Hit::Row(0)),
        (
            false,
            vec![Command::Edit(Edit::Set(
                Field::Pad(0, Button::R2),
                "None".into()
            ))]
        )
    );
}

#[test]
fn changing_devices_keeps_the_page_but_discards_stale_touches() {
    let mut menu = options();
    let (x, y) = point(&menu, Hit::Tab(1));
    assert!(!menu.pointer(true, x, y, |_| panic!()));
    menu.reset_graphics();
    layout(&mut menu);
    assert!(!menu.pointer(false, x, y, |_| panic!()));
    assert!(menu.panel.page == Page::Frontend);
    assert_eq!(tap(&mut menu, Hit::Tab(1)), (false, vec![]));
    assert!(menu.panel.page == Page::Emulator);
}

#[test]
fn controls_prioritize_the_current_ports_layout_without_losing_other_bindings() {
    use crate::settings::InputDescriptor;
    use Button::{A, B, L, R, Select, Start, X, Y};

    let common = [
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
        A,
        B,
        Start,
        Select,
    ];
    for (extra, expected) in [
        // NES, GB, GBA and SNES respectively.
        (vec![], vec![]),
        (vec![(X, "Turbo A"), (Y, "Turbo B")], vec![X, Y]),
        (
            vec![(X, "Unused"), (Y, "Unused"), (L, "L"), (R, "R")],
            vec![L, R],
        ),
        (
            vec![(X, "X"), (Y, "Y"), (L, "L"), (R, "R")],
            vec![X, Y, L, R],
        ),
    ] {
        let mut snapshot = settings();
        let descriptor = |button: Button, label: &str| InputDescriptor {
            port: 0,
            device: 1,
            index: 0,
            id: button as u32,
            description: label.into(),
        };
        snapshot
            .descriptors
            .extend(common.map(|b| descriptor(b, &format!("{b:?}"))));
        snapshot
            .descriptors
            .extend(extra.iter().map(|&(b, name)| descriptor(b, name)));
        snapshot.descriptors.push(InputDescriptor {
            port: 1,
            ..descriptor(X, "Player two")
        });
        let rows = pages::rows(
            &Page::Controls,
            Some(&snapshot),
            0,
            Platform::Android.capabilities(),
            None,
        );
        assert_eq!(rows.len(), 2 + Button::ALL.len());
        let Target::Choose(stick) = &rows.last().unwrap().target else {
            panic!()
        };
        assert_eq!(stick.field, Field::StickDpad(0));
        assert_eq!(stick.values.len(), 5);
        let mut active = common[..6].to_vec();
        active.extend(expected);
        active.extend([Start, Select]);
        for (row, button) in rows[1..].iter().zip(active) {
            let Target::Choose(choice) = &row.target else {
                panic!()
            };
            assert_eq!(choice.field, Field::Pad(0, button));
            assert_eq!(choice.values.len(), 1 + Button::ALL.len());
        }
        if extra.contains(&(X, "Turbo A")) {
            assert_eq!(rows[7].label, "Button X · Turbo A");
        }
        let second = pages::rows(
            &Page::Controls,
            Some(&snapshot),
            1,
            Platform::MiyooMini.capabilities(),
            None,
        );
        assert_eq!(second[1].label, "Button X · Player two");
        assert_eq!(second.len(), rows.len());
    }
}

#[test]
fn settings_title_follows_the_category_not_the_pause_action() {
    let mut menu = options();
    assert_eq!(menu.panel.name, "Game settings");
    enter(&mut menu, &[PageDown, Accept]);
    assert_eq!(menu.panel.name, "Video");
    assert_eq!(menu.tab(), Some(1));
    enter(&mut menu, &[PageDown]);
    assert_eq!(menu.panel.name, "Game settings");
    assert_eq!(menu.tab(), Some(2));
    enter(&mut menu, &[Back]);
    assert_eq!(menu.panel.selected().unwrap().label, "Game Settings");
}

#[test]
fn slot_arrows_are_inside_the_preview_not_the_footer() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    layout(&mut menu);
    enter(&mut menu, &[Down]);
    for key in [Left, Right] {
        let (x, y) = point(&menu, Hit::Key(key));
        assert!(x > 180. && (135.0..190.0).contains(&y), "{x}, {y}");
    }
}

fn select_slot(menu: &mut Menu, hit: Hit, expected: u8) -> usize {
    let (resume, commands) = tap(menu, hit);
    assert!(!resume);
    let [Command::SelectSlot { number, request }] = commands[..] else {
        panic!("expected one selection: {commands:?}")
    };
    assert_eq!(number, expected);
    request
}

#[test]
fn slot_dots_wrap_and_follow_queued_moves_without_saving() {
    let mut menu = Menu::new("Test Game", Platform::Desktop);
    layout(&mut menu);
    enter(&mut menu, &[Down]);
    menu.observe_slot(
        &Slot {
            number: 0,
            preview: Preview::Legacy,
        },
        None,
    );
    layout(&mut menu);
    assert!(menu.saved[0]);
    for i in 0..SLOT_COUNT {
        point(&menu, Hit::Slot(i));
    }
    select_slot(&mut menu, Hit::Slot(9), 9);
    let request = select_slot(&mut menu, Hit::Slot(7), 7);
    assert_eq!(tap(&mut menu, Hit::Slot(7)), (false, vec![]));
    assert_eq!(menu.destination(), 7);
    menu.observe_slot(
        &Slot {
            number: 7,
            preview: Preview::Empty,
        },
        Some(request),
    );
    layout(&mut menu);
    assert_eq!(menu.requested_slot, None);
    assert!(!menu.saved[7]);
    select_slot(&mut menu, Hit::Slot(0), 0);
    assert_eq!(menu.frame.as_ref().unwrap().confirm(), Some(&Hit::Row(1)));
}

#[test]
fn player_default_changes_only_the_mapping_view() {
    let mut menu = options();
    enter(&mut menu, &[PageDown, PageDown, Right]);
    assert_eq!(menu.player, 1);
    assert_eq!(tap(&mut menu, Hit::Key(Clear)), (false, vec![]));
    assert_eq!(menu.player, 0);
    assert_eq!(menu.panel.selected().unwrap().value, "1");
}

#[test]
fn category_route_follows_its_registration_and_never_commits_an_orphan_picker() {
    let mut menu = options();
    enter(&mut menu, &[PageDown, Accept, Accept, Up]);
    let mut renamed = settings();
    renamed.categories[0].description = "Display".into();
    menu.update(Arc::new(renamed));
    layout(&mut menu);
    assert_eq!(menu.panel.name, "Display");
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(0));

    // The option still names the old category, but is now an inline choice.
    let mut ungrouped = settings();
    ungrouped.categories.clear();
    menu.update(Arc::new(ungrouped));
    assert!(menu.frame.is_none());
    assert!(menu.picker.is_none());
    assert!(menu.panel.page == Page::Emulator);
    assert_eq!(menu.panel.selected().unwrap().label, "Video: color");
    assert!(!menu.dispatch(Accept, false, |_| panic!("stale apply")));
    assert!(menu.picker.is_some());
}

#[test]
fn malformed_slot_observations_cannot_replace_the_last_valid_preview() {
    let mut menu = Menu::new("Test", Platform::Desktop);
    menu.observe_slot(
        &Slot {
            number: 2,
            preview: Preview::Legacy,
        },
        None,
    );
    for number in [SLOT_COUNT, u8::MAX] {
        menu.observe_slot(
            &Slot {
                number,
                preview: Preview::Empty,
            },
            None,
        );
        assert_eq!(menu.destination(), 2);
        assert!(matches!(menu.slot.preview, Preview::Legacy));
        assert!(menu.saved[2]);
    }
}

#[test]
fn returning_to_the_same_slot_waits_for_the_worker_not_the_pending_placeholder() {
    let mut menu = Menu::new("Test", Platform::Android);
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Row(1)), (false, vec![Command::Preview]));
    let first = select_slot(&mut menu, Hit::Key(Right), 1);
    let last = select_slot(&mut menu, Hit::Key(Left), 0);
    // The original preview for 0 arrives before the two moves. Neither
    // this nor the first move can acknowledge the return to slot 0.
    let zero = Slot {
        number: 0,
        preview: Preview::Legacy,
    };
    menu.sync(None, None, &zero, None);
    layout(&mut menu);
    menu.sync(
        None,
        None,
        &Slot {
            number: 1,
            preview: Preview::Empty,
        },
        Some(first),
    );
    layout(&mut menu);
    assert_eq!(tap(&mut menu, Hit::Slot(0)), (false, vec![]));
    assert_eq!(menu.requested_slot, Some((last, 0)));
    menu.sync(None, None, &zero, Some(last));
    layout(&mut menu);
    assert_eq!(menu.requested_slot, None);
    assert!(menu.saved[0]);
}

#[test]
fn settings_refreshes_only_rebuild_dependent_levels_and_release_superseded_snapshots() {
    let mut menu = options();
    let snapshot = menu.settings.as_ref().unwrap();
    let old = Arc::downgrade(snapshot);
    menu.update(snapshot.clone());
    assert!(menu.frame.is_some());
    // A new tab has not been measured. Updating only the root and Controls
    // must not give a queued movement a fictitious one-row emulator viewport.
    assert!(!menu.dispatch(PageDown, false, |_| panic!()));
    let mut next = settings();
    next.front.set(Field::Pad(1, Button::A), "B");
    menu.update(Arc::new(next));
    menu.apply_snapshot(None, Some(Undo::Save));
    assert!(old.upgrade().is_none());
    assert!(menu.panel.cursor.selected().is_none());
    layout(&mut menu);
    enter(&mut menu, &[Accept, Accept]);
    let previous = Arc::downgrade(menu.settings.as_ref().unwrap());
    let mut next = settings();
    next.disc = Some(DiscStatus {
        current: Some(0),
        count: 2,
    });
    menu.update(Arc::new(next));
    assert!(previous.upgrade().is_none());
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(1));
    enter(&mut menu, &[Back, Back, Last]);
    assert_eq!(menu.panel.selected().unwrap().label, "Disc");
    assert_eq!(tap(&mut menu, Hit::Tab(1)), (false, vec![]));
    assert_eq!(menu.panel.selected().unwrap().label, "Video");
    enter(&mut menu, &[Back]);
    assert_eq!(menu.panel.selected().unwrap().label, "Game Settings");
    assert_eq!(menu.panel.rows[3].label, "Undo Save State");
}

#[test]
fn one_preview_per_visit_but_every_save_undo_and_load_retry_reaches_the_worker() {
    let mut menu = Menu::new("Test", Platform::Desktop);
    let snapshot = Arc::new(settings());
    menu.update(snapshot.clone());
    layout(&mut menu);
    let mut commands = Vec::new();
    for key in [Down, Accept, Accept, Down, Up, Down] {
        assert!(!menu.dispatch(key, false, |cmd| commands.push(cmd)));
        menu.update(snapshot.clone());
        menu.apply_snapshot(None, Some(Undo::Save));
    }
    assert_eq!(commands, [Command::Preview, Command::Save, Command::Save]);
    commands.clear();
    for key in [Down, Accept, Accept, Up, Accept, Accept] {
        assert!(!menu.dispatch(key, false, |cmd| commands.push(cmd)));
    }
    let [
        Command::Undo,
        Command::Undo,
        Command::Preview,
        Command::LoadFromMenu(first),
        Command::LoadFromMenu(second),
    ] = commands[..]
    else {
        panic!("{commands:?}")
    };
    assert_ne!(first, second);
    assert!(!menu.finish_request(first, true));
    assert!(!menu.finish_request(second, false));
    assert!(!menu.finish_request(second, true));
    commands.clear();
    for key in [Accept, First, Down, Left, Right] {
        assert!(!menu.dispatch(key, false, |cmd| commands.push(cmd)));
    }
    let [
        Command::LoadFromMenu(last),
        Command::Preview,
        Command::SelectSlot { number: 9, .. },
        Command::SelectSlot { number: 0, .. },
    ] = commands[..]
    else {
        panic!("{commands:?}")
    };
    assert!(menu.finish_request(last, true));
    assert!(!menu.finish_request(last, true));
}

#[test]
fn equivalent_worker_snapshots_do_not_swallow_reapplies_or_replay_confirmations() {
    let mut menu = options();
    for _ in 0..2 {
        assert_eq!(tap(&mut menu, Hit::Row(0)), (false, vec![]));
        assert_eq!(
            tap(&mut menu, Hit::Row(0)),
            (
                false,
                vec![Command::Edit(Edit::Set(Field::Scale, "Fit".into()))]
            )
        );
        menu.update(Arc::new(settings()));
        layout(&mut menu);
    }
    enter(&mut menu, &[PageUp, Last]);
    for _ in 0..2 {
        assert!(!menu.dispatch(Accept, false, |_| panic!()));
        let mut changed = settings();
        changed.game = false;
        menu.update(Arc::new(changed));
        assert!(!menu.dispatch(Accept, true, |_| panic!()));
        assert_eq!(menu.confirming, Some(Action::Edit(Edit::Restore)));
        let mut commands = Vec::new();
        assert!(!menu.dispatch(Accept, false, |cmd| commands.push(cmd)));
        assert_eq!(commands, [Command::Edit(Edit::Restore)]);
        assert!(menu.confirming.is_none());
        menu.update(Arc::new(settings()));
        layout(&mut menu);
    }
}

#[test]
fn controller_refresh_follows_the_port_and_binding_but_retires_a_held_target() {
    let mut menu = options();
    enter(&mut menu, &[PageDown, PageDown, Right]);
    enter(&mut menu, &[Down; 6]);
    enter(&mut menu, &[Accept]);
    let highlighted = menu.picker.as_ref().unwrap().selected().unwrap();
    let (x, y) = point(&menu, Hit::Row(highlighted));
    assert!(!menu.pointer(true, x, y, |_| panic!()));

    let mut next = settings();
    next.descriptors.push(crate::settings::InputDescriptor {
        port: 1,
        device: 1,
        index: 0,
        id: Button::B as u32,
        description: "Jump".into(),
    });
    next.front.set(Field::Pad(1, Button::B), "A");
    menu.update(Arc::new(next));
    assert!(menu.frame.is_none());
    layout(&mut menu);
    assert!(!menu.pointer(false, x, y, |_| panic!("stale binding")));
    let row = menu.panel.selected().unwrap();
    assert_eq!((&*row.label, &*row.value), ("Button B · Jump", "A"));
    assert_eq!(menu.panel.cursor.selected(), Some(1));
    assert_eq!(menu.picker.as_ref().unwrap().selected(), Some(highlighted));
    assert_eq!(
        tap(&mut menu, Hit::Row(0)),
        (
            false,
            vec![Command::Edit(Edit::Set(
                Field::Pad(1, Button::B),
                "None".into()
            ))]
        )
    );
}
