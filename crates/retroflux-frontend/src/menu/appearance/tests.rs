use super::*;
use crate::menu::{Menu, Movement};
use retroflux_ui::{Navigation, Ui, Viewport};
use std::time::{Duration, Instant};

mod switching;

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
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(100));
    menu.apply(Message::Back);
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    assert_eq!(first_hit(&mut menu, &mut ui), Some(Message::Open(0)));
    menu.apply(Message::Settings);
    assert!(menu.can_go_back());
    assert_eq!(focused(&mut menu, &mut ui), Message::Sizes);
    menu.apply(Message::Sizes);
    assert_eq!(focused(&mut menu, &mut ui), Message::Zoom(100));
    menu.apply(Message::Back);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(focused(&mut menu, &mut ui), Message::ThemeOption(0));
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
