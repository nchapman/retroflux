use super::*;
use crate::windowed::settings::{Frontend, Shortcuts, Video};
use KeyCode::*;
use retroflux_input::{Button, PLAYERS};
use retroflux_libretro::{CoreOption, CoreOptionCategory};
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
