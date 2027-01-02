use super::*;
use crate::menu::{Menu, Movement};
use retroflux_ui::{Navigation, Ui, Viewport};
use std::time::{Duration, Instant};

mod switching;

#[test]
fn device_details_distinguish_unavailable_battery_from_zero_and_charging() {
    let info = DeviceInfo {
        model: "Sample handheld".into(),
        firmware: "Example OS 2".into(),
        library_renderer: "Example renderer",
    };
    let battery = |percent, charging| Some(crate::menu::Battery { percent, charging });
    let value = |sample| DeviceDetail::Battery.row(&info, sample).1;
    assert_eq!(value(None), "Unavailable");
    assert_eq!(value(battery(101, false)), "Unavailable");
    assert_eq!(value(battery(0, true)), "0% · Charging");
    assert_eq!(value(battery(100, false)), "100% · Not charging");
    assert_eq!(DeviceDetail::Model.row(&info, None).1, info.model);
    assert_eq!(DeviceDetail::Firmware.row(&info, None).1, info.firmware);
    assert_eq!(
        DeviceDetail::Renderer.row(&info, None).1,
        info.library_renderer
    );
}

fn theme(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("capabilities.xml"), r#"<themeCapabilities>
        <variant name="full"><selectable>true</selectable><label>Full</label><label language="fr_FR">Complet</label></variant>
        <variant name="internal"/>
        <variant name="half"><selectable>true</selectable></variant>
        <colorScheme name="dark"/><colorScheme name="light"/>
        <fontSize>small</fontSize><fontSize>medium</fontSize>
        <aspectRatio>4:3</aspectRatio><language>en_US</language><language>fr_FR</language>
        <transitions name="custom"><systemToGamelist>slide</systemToGamelist></transitions>
        <transitions name="hidden"><selectable>false</selectable><systemToGamelist>slide</systemToGamelist></transitions>
        <suppressTransitionProfiles><entry>builtin-slide</entry></suppressTransitionProfiles>
    </themeCapabilities>"#).unwrap();
    fs::write(
        dir.join("theme.xml"),
        r#"<theme>
        <view name="system"><textlist name="systems"/></view>
        <variant name="half"><view name="system"><textlist name="systems">
        <pos>0.5 0</pos><size>0.5 1</size></textlist></view></variant>
    </theme>"#,
    )
    .unwrap();
}

fn viewport() -> Viewport {
    Viewport::new(640, 480, 480., 1.).unwrap()
}

fn focused(menu: &mut Menu, ui: &mut Ui) -> Message {
    *menu.layout(ui, viewport()).confirm().unwrap()
}

fn first_hit(menu: &mut Menu, ui: &mut Ui) -> Option<Message> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = menu.layout(ui, viewport());
        if !menu.loading() {
            return frame.hit_test(5., 55.).copied();
        }
        assert!(Instant::now() < deadline);
        menu.update();
        std::thread::yield_now();
    }
}

#[test]
fn start_preserves_stock_size_picker_and_themed_choices_rebuild_scenes() {
    let dir = tempfile::tempdir().unwrap();
    theme(dir.path());
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    menu.apply(Message::Sizes);
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(100));
    menu.apply(Message::Back);
    menu.apply(Message::Back);
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    assert_eq!(first_hit(&mut menu, &mut ui), Some(Message::Open(0)));
    menu.apply(Message::Settings);
    assert!(menu.can_go_back());
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    menu.apply(Message::Sizes);
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(100));
    menu.apply(Message::Back);
    for action in [
        Message::AppOption(AppSetting::AccentColor),
        Message::ThemeOption(1),
        Message::ThemeOption(0),
    ] {
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
        assert_eq!(focused(&mut menu, &mut ui), action);
    }
    menu.apply(Message::ThemeOption(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeValue(0));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeValue(1));
    menu.apply(Message::ThemeValue(1));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(0));
    menu.apply(Message::Back);
    assert!(!menu.can_go_back());
    assert_eq!(first_hit(&mut menu, &mut ui), None);
    assert_eq!(focused(&mut menu, &mut ui), Message::Open(0));
    menu.apply(Message::Settings);
    menu.apply(Message::ThemeOption(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeValue(1));
    fs::remove_file(dir.path().join("capabilities.xml")).unwrap();
    menu.apply(Message::ThemeValue(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeValue(1));
    menu.apply(Message::Back);
    menu.apply(Message::Back);
    assert_eq!(first_hit(&mut menu, &mut ui), None);
}

#[test]
fn manifest_options_use_selectable_names_localized_labels_and_engine_order() {
    let dir = tempfile::tempdir().unwrap();
    theme(dir.path());
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let runtime = menu.theme.as_mut().unwrap();
    let options = &runtime.options;
    let names = |index: usize| {
        options.rows[index]
            .choices
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(0), ["full", "half"]);
    assert_eq!(names(1), ["dark", "light"]);
    assert_eq!(names(2), ["medium", "small"]);
    assert_eq!(names(3), ["automatic", "4:3"]);
    assert_eq!(
        names(4),
        ["automatic", "custom", "builtin-instant", "builtin-fade"]
    );
    assert_eq!(names(5), ["automatic", "en_US", "fr_FR"]);
    assert!(options.selection(6, 0).is_none());
    assert!(options.selection(0, 2).is_none());
    for (i, value) in [1, 1, 1, 1, 1, 2].into_iter().enumerate() {
        runtime.choose(i, value).unwrap();
    }
    let settings = &runtime.options.settings;
    assert_eq!(settings.variant, "half");
    assert_eq!(settings.color_scheme, "light");
    assert_eq!(settings.font_size, "small");
    assert_eq!(settings.aspect_ratio, "4:3");
    assert_eq!(settings.transitions, "custom");
    assert_eq!(settings.language, "fr_FR");
    let first = &runtime.options.rows[0].choices[0];
    assert_eq!(label(first, &settings.language), "Complet");
    assert_eq!(label(first, "de_DE"), "Full");
}

#[test]
fn local_preferences_are_theme_scoped_and_never_override_explicit_settings() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let library = Library {
        root: base.join("roms"),
        options: Default::default(),
    };
    fs::create_dir(&library.root).unwrap();
    let data = base.join("ES-DE");
    fs::create_dir(&data).unwrap();
    let path = base.join("Theme");
    theme(&path);
    for unsafe_base in [&path, &library.root, &data] {
        assert!(Storage::new(&library, unsafe_base).file(&path).is_none());
    }
    let storage = Storage::new(&library, base);
    let load =
        |settings| super::super::theme::Runtime::new(&path, settings, Some(&storage)).unwrap();
    let mut runtime = load(Settings::default());
    runtime.choose(0, 1).unwrap();
    assert!(runtime.options.enabled("Video Previews"));
    runtime.choose(6, 1).unwrap();
    let reloaded = load(Settings::default());
    assert!(!reloaded.options.enabled("Video Previews"));
    assert!(reloaded.options.enabled("Animations"));
    assert_eq!(reloaded.options.settings.variant, "half");
    let mut explicit = load(Settings {
        variant: "full".into(),
        ..Settings::default()
    });
    explicit.choose(1, 1).unwrap();
    assert_eq!(explicit.options.settings.variant, "full");
    let restored = load(Settings::default()).options.settings;
    assert_eq!(restored.variant, "half");
    assert_eq!(restored.color_scheme, "light");
    let file = storage.file(&path).unwrap();
    assert_ne!(storage.file(&data), Some(file.clone()));
    assert!(!fs::read_to_string(&file).unwrap().contains("half"));
    fs::write(&file, "Variant=bogus\n").unwrap();
    assert!(
        load(Settings::default())
            .options
            .settings
            .variant
            .is_empty()
    );
    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&path, other.path().join(".retroflux")).unwrap();
        assert!(Storage::new(&library, other.path()).file(&path).is_none());
    }
}

#[test]
fn appearance_from_game_actions_blocks_launch_and_restores_the_selected_game() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/Game.gb"), []).unwrap();
    let path = dir.path().join("Theme");
    theme(&path);
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().to_owned(),
        true,
        &["gb"],
    );
    menu.load_optional_theme(&path);
    let mut ui = crate::ui::new();
    first_hit(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    first_hit(&mut menu, &mut ui);
    assert!(menu.playable());
    menu.apply(Message::Actions);
    focused(&mut menu, &mut ui);
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Settings);
    menu.apply(Message::Settings);
    assert!(!menu.playable());
    assert!(menu.apply(Message::Browse(0)).is_none());
    assert!(menu.apply(Message::StartFresh).is_none());
    menu.apply(Message::Back);
    assert!(menu.playable());
    assert_eq!(focused(&mut menu, &mut ui), Message::Browse(0));
}

#[test]
fn direct_adjustments_and_cancelled_choices_keep_the_appearance_cursor() {
    let dir = tempfile::tempdir().unwrap();
    theme(dir.path());
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Sizes);
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(menu.percent(), 105);
    for _ in 0..3 {
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
    }
    assert!(menu.navigate(Movement::Right, false));
    menu.apply(Message::ThemeOption(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeValue(1));
    assert!(menu.navigate(Movement::List(Navigation::Up), false));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(0));
    assert_eq!(
        menu.theme.as_ref().unwrap().options.settings.variant,
        "half"
    );
    menu.apply(Message::AppDefault);
    assert_eq!(
        menu.theme.as_ref().unwrap().options.settings.variant,
        "full"
    );
    menu.apply(Message::AppTab(1));
    menu.apply(Message::ThemeOption(6));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(6));
    assert!(
        !menu
            .theme
            .as_ref()
            .unwrap()
            .options
            .enabled("Video Previews")
    );
    assert!(menu.navigate(Movement::Left, false));
    assert!(
        menu.theme
            .as_ref()
            .unwrap()
            .options
            .enabled("Video Previews")
    );
}

#[test]
fn pointer_steps_move_focus_and_share_the_keyboard_value_rules() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    let tap = |menu: &mut Menu, ui: &mut Ui, action| {
        let frame = menu.layout(ui, viewport());
        for y in (0..480).step_by(4) {
            for x in (0..640).step_by(4) {
                let (x, y) = (x as f32, y as f32);
                if frame.hit_test(x, y) == Some(&action) {
                    let message = frame.press(x, y).unwrap().release(&frame, x, y).unwrap();
                    assert!(menu.apply(message).is_none());
                    return;
                }
            }
        }
        panic!("missing target {action:?}");
    };
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    tap(&mut menu, &mut ui, Message::AppTab(1));
    tap(&mut menu, &mut ui, Message::Step(0, false));
    assert_eq!(menu.transition(), Transition::Instant);
    assert_eq!(
        focused(&mut menu, &mut ui),
        Message::AppOption(AppSetting::GameTransition)
    );
    tap(&mut menu, &mut ui, Message::AppDefault);
    assert_eq!(menu.transition(), Transition::Reveal);
    tap(&mut menu, &mut ui, Message::AppTab(0));
    tap(&mut menu, &mut ui, Message::Step(1, true));
    assert_eq!(menu.percent(), 105);
    assert_eq!(focused(&mut menu, &mut ui), Message::Sizes);
    tap(&mut menu, &mut ui, Message::AppDefault);
    assert_eq!(menu.percent(), 100);
    tap(&mut menu, &mut ui, Message::Step(2, true));
    assert_ne!(menu.accent(), MINT);
    tap(&mut menu, &mut ui, Message::AppDefault);
    assert_eq!(menu.accent(), MINT);
}

#[test]
fn stock_settings_step_cancel_and_commit_without_an_installed_theme() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    assert_eq!(menu.transition(), Transition::Reveal);
    assert_eq!(menu.accent(), MINT);
    menu.apply(Message::Settings);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    menu.apply(Message::Themes);
    assert_eq!(focused(&mut menu, &mut ui), Message::SelectTheme(0));
    menu.apply(Message::SelectTheme(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Sizes);
    assert!(menu.navigate(Movement::Left, false));
    assert_eq!(menu.percent(), 95);
    assert!(menu.navigate(Movement::NextGroup, false));
    let transitions = Message::AppOption(AppSetting::GameTransition);
    assert_eq!(focused(&mut menu, &mut ui), transitions);
    for effect in [
        Transition::Iris,
        Transition::Shutter,
        Transition::Fade,
        Transition::Instant,
        Transition::Reveal,
    ] {
        assert!(menu.navigate(Movement::Right, false));
        assert_eq!(menu.transition(), effect);
    }
    menu.apply(transitions);
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(0));
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(4));
    menu.apply(Message::Back);
    assert_eq!(menu.transition(), Transition::Reveal);
    assert_eq!(focused(&mut menu, &mut ui), transitions);
    menu.apply(transitions);
    menu.apply(Message::AppValue(5));
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(0));
    menu.apply(Message::AppValue(3));
    assert_eq!(menu.transition(), Transition::Fade);
    assert_eq!(focused(&mut menu, &mut ui), transitions);
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Licenses);
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    let colors = Message::AppOption(AppSetting::AccentColor);
    assert_eq!(focused(&mut menu, &mut ui), colors);
    assert!(menu.navigate(Movement::Left, false));
    assert_eq!(menu.accent(), Color::rgb(255, 213, 104));
    menu.apply(colors);
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(5));
    assert!(menu.navigate(Movement::List(Navigation::Up), false));
    let coral = focused(&mut menu, &mut ui);
    assert_eq!(coral, Message::AppValue(4));
    assert_eq!(menu.accent(), Color::rgb(255, 213, 104));
    menu.apply(coral);
    assert_eq!(focused(&mut menu, &mut ui), colors);
    menu.apply(Message::Back);
    assert_eq!(menu.accent(), Color::rgb(255, 150, 126));
    assert_eq!(menu.transition(), Transition::Fade);
    assert_eq!(menu.percent(), 95);
}

#[test]
fn tabs_follow_the_active_installation_and_keep_native_option_indices() {
    let dir = tempfile::tempdir().unwrap();
    theme(&dir.path().join("Themes/Test"));
    let mut menu = Menu::default();
    menu.load_optional_theme(&dir.path().join("Theme"));
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    menu.apply(Message::AppTab(2));
    assert_eq!(focused(&mut menu, &mut ui), Message::Licenses);
    menu.apply(Message::AppTab(0));
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.theme.is_some());
    assert!(menu.navigate(Movement::PreviousGroup, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(5));
    menu.apply(Message::Step(0, true));
    assert_eq!(
        menu.theme.as_ref().unwrap().options.settings.language,
        "en_US"
    );
    assert!(menu.navigate(Movement::List(Navigation::PageUp), false));
    assert_eq!(
        focused(&mut menu, &mut ui),
        Message::AppOption(AppSetting::GameTransition)
    );
    for index in [3, 4, 6, 7] {
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
        assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(index));
    }
    menu.apply(Message::ThemeOption(7));
    assert!(!menu.theme.as_ref().unwrap().options.enabled("Animations"));
    menu.apply(Message::AppDefault);
    assert!(menu.theme.as_ref().unwrap().options.enabled("Animations"));
    menu.apply(Message::AppTab(0));
    menu.apply(Message::AppDefault);
    assert!(menu.theme.is_none());
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::PreviousGroup, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Licenses);
    assert!(menu.navigate(Movement::PreviousGroup, false));
    assert_eq!(
        focused(&mut menu, &mut ui),
        Message::AppOption(AppSetting::GameTransition)
    );
}

#[test]
fn modal_input_stays_in_the_picker_and_size_stops_at_the_limit() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    menu.apply(Message::Step(2, true));
    let colors = Message::AppOption(AppSetting::AccentColor);
    menu.apply(colors);
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(1));
    menu.apply(Message::AppTab(1));
    menu.apply(Message::AppDefault);
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::AppValue(2));
    menu.apply(Message::Back);
    assert_eq!(menu.accent(), ACCENTS[1].1);
    assert_eq!(focused(&mut menu, &mut ui), colors);
    menu.apply(Message::Sizes);
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(100));
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    assert!(!menu.navigate(Movement::Right, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(125));
    menu.apply(Message::Zoom(125));
    assert!(!menu.navigate(Movement::Right, false));
    assert_eq!(menu.percent(), 125);
}

#[test]
fn sparse_theme_skips_unsupported_fields_but_always_offers_licenses() {
    let dir = tempfile::tempdir().unwrap();
    theme(dir.path());
    fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    assert_eq!(
        focused(&mut menu, &mut ui),
        Message::AppOption(AppSetting::AccentColor)
    );
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(
        focused(&mut menu, &mut ui),
        Message::AppOption(AppSetting::GameTransition)
    );
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(0));
    assert!(menu.navigate(Movement::NextGroup, false));
    if cfg!(feature = "theme-sounds") {
        assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(3));
        menu.apply(Message::ThemeOption(3));
        assert!(
            !menu
                .theme
                .as_ref()
                .unwrap()
                .options
                .enabled("Navigation Sounds")
        );
    } else {
        assert_eq!(focused(&mut menu, &mut ui), Message::Licenses);
    }
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
}

#[test]
fn handheld_credits_can_read_dependencies_offline_and_return_to_the_same_row() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    menu.apply(Message::Settings);
    menu.apply(Message::AppTab(2));
    menu.apply(Message::Licenses);
    assert_eq!(focused(&mut menu, &mut ui), Message::License(0));
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    let dependencies = focused(&mut menu, &mut ui);
    menu.apply(dependencies);
    assert_eq!(focused(&mut menu, &mut ui), Message::License(0));
    menu.apply(Message::License(1));
    let page = menu.layout(&mut ui, viewport());
    assert_eq!(page.confirm(), None);
    assert_eq!(menu.source_link(), None);
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut menu, &mut ui), Message::License(1));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut menu, &mut ui), dependencies);
}

#[test]
fn binary_switches_ignore_held_directions() {
    let dir = tempfile::tempdir().unwrap();
    theme(dir.path());
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    menu.apply(Message::Settings);
    menu.apply(Message::AppTab(1));
    menu.apply(Message::ThemeOption(6));
    assert!(menu.navigate(Movement::Right, false));
    assert!(!menu.navigate(Movement::Right, true));
    assert!(!menu.navigate(Movement::Left, true));
    assert!(
        menu.theme
            .as_ref()
            .unwrap()
            .options
            .enabled("Video Previews")
    );
}
