use super::*;

fn library(base: &Path) -> Menu {
    let root = base.join("ROMs");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/Game.gb"), []).unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        base.into(),
        true,
        &["gb"],
    );
    menu.load_optional_theme(&base.join("Theme"));
    menu
}

fn open(menu: &mut Menu, ui: &mut Ui) -> Message {
    menu.apply(Message::Settings);
    assert_eq!(focused(menu, ui), Message::Themes);
    menu.apply(Message::Themes);
    focused(menu, ui)
}

#[test]
fn switch_from_stock_and_back_without_losing_the_game_or_launching_it() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    theme(&base.join("Themes/New"));
    let mut menu = library(base);
    let mut ui = crate::ui::new();
    first_hit(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    first_hit(&mut menu, &mut ui);
    assert!(menu.playable());
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(0));
    assert!(!menu.playable());
    assert!(menu.apply(Message::Browse(0)).is_none());
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let select = focused(&mut menu, &mut ui);
    assert_eq!(select, Message::SelectTheme(1));
    assert!(menu.apply(select).is_none());
    assert!(menu.playable());
    first_hit(&mut menu, &mut ui);
    assert_eq!(focused(&mut menu, &mut ui), Message::Browse(0));
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(1));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    menu.apply(Message::Themes);
    menu.apply(Message::SelectTheme(0));
    assert!(menu.theme.is_none());
    assert_eq!(focused(&mut menu, &mut ui), Message::Browse(0));
}

#[test]
fn explicit_override_is_temporary_and_missing_saved_install_falls_back_to_default() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let default = base.join("Theme");
    let collection = base.join("Themes");
    let other = collection.join("Zebra");
    theme(&default);
    theme(&other);
    let mut ui = crate::ui::new();
    let mut menu = library(base);
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(1));
    menu.apply(Message::SelectTheme(2));
    drop(menu);
    // Inserting an earlier choice must not change the saved selection.
    theme(&collection.join("Alpha"));
    let mut menu = library(base);
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(3));
    menu.load_themes(&default, &collection, Some(&default), None)
        .unwrap();
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(2));
    drop(menu);
    let mut menu = library(base);
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(3));
    drop(menu);
    fs::remove_dir_all(other).unwrap();
    let mut menu = library(base);
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(2));
    menu.apply(Message::SelectTheme(0));
    drop(menu);
    assert_eq!(open(&mut library(base), &mut ui), Message::SelectTheme(0));
}

#[test]
fn invalid_manifests_are_skipped_and_failed_switches_keep_the_old_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    theme(&base.join("Theme"));
    let other = base.join("Themes/Zebra");
    theme(&other);
    theme(&base.join("Themes/.staged"));
    theme(&base.join("Themes/broken"));
    fs::write(base.join("Themes/broken/capabilities.xml"), "bad").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, base.join("Themes/linked")).unwrap();
    let mut menu = library(base);
    let mut ui = crate::ui::new();
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(1));
    menu.navigate(Movement::List(Navigation::Last), false);
    assert_eq!(focused(&mut menu, &mut ui), Message::SelectTheme(2));
    fs::write(other.join("capabilities.xml"), "bad").unwrap();
    menu.apply(Message::SelectTheme(2));
    assert_eq!(focused(&mut menu, &mut ui), Message::Back);
    menu.apply(Message::Back);
    menu.apply(Message::Back);
    menu.apply(Message::Back);
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(1));
}

#[test]
#[ignore = "requires ESDE and THEME checkouts, see docs/emulationstation-themes.md"]
fn switch_upstream_themes() {
    let art = PathBuf::from(std::env::var_os("THEME").unwrap());
    let themes = PathBuf::from(std::env::var_os("ESDE").unwrap()).join("themes");
    let mut menu = Menu::default();
    menu.load_themes(&art, &themes, None, None).unwrap();
    let mut ui = crate::ui::new();
    for (name, next) in [("Art Book Next", "Modern"), ("Modern", "Art Book Next")] {
        first_hit(&mut menu, &mut ui);
        assert_eq!(focused(&mut menu, &mut ui), Message::Open(0));
        let Message::SelectTheme(current) = open(&mut menu, &mut ui) else {
            panic!()
        };
        assert_eq!(menu.themes.label(Some(current)), name);
        let target = (0..menu.themes.len())
            .find(|&i| menu.themes.label(Some(i)) == next)
            .unwrap();
        menu.apply(Message::SelectTheme(target));
        assert!(menu.theme.is_some() && menu.picker.is_none());
    }
}

#[test]
fn switching_to_stock_keeps_recent_at_root_index_zero() {
    let dir = tempfile::tempdir().unwrap();
    theme(&dir.path().join("Theme"));
    fs::create_dir_all(dir.path().join("ES-DE/gamelists")).unwrap();
    let mut menu = library(dir.path());
    let mut ui = crate::ui::new();
    first_hit(&mut menu, &mut ui);
    assert_eq!(focused(&mut menu, &mut ui), Message::Browse(0));
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(1));
    menu.apply(Message::SelectTheme(0));
    first_hit(&mut menu, &mut ui);
    assert!(!menu.can_go_back());
    assert_eq!(focused(&mut menu, &mut ui), Message::Browse(0));
    menu.apply(Message::Browse(0));
    assert_eq!(
        menu.browser.as_ref().unwrap().location(),
        &retroflux_browser::Location::Recent
    );
}

#[test]
fn themed_back_hint_returns_from_first_system_to_root() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Theme");
    theme(&path);
    fs::write(
        path.join("theme.xml"),
        r#"<theme><view name="system,gamelist">
        <textlist name="list"/><helpsystem name="help"><entries>b</entries>
        <pos>0.5 0.5</pos><origin>0.5 0.5</origin></helpsystem></view></theme>"#,
    )
    .unwrap();
    let mut menu = library(dir.path());
    let mut ui = crate::ui::new();
    first_hit(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    first_hit(&mut menu, &mut ui);
    assert!(menu.can_go_back());
    let frame = menu.layout(&mut ui, viewport());
    let hit = frame.hit_test(320., 240.).copied();
    assert_eq!(hit, Some(Message::Back));
    menu.apply(hit.unwrap());
    assert!(!menu.can_go_back());
}

#[test]
fn paging_the_theme_picker_moves_focus_without_installing_a_theme() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..15 {
        theme(&dir.path().join(format!("Themes/Theme{i:02}")));
    }
    let mut menu = library(dir.path());
    let mut ui = crate::ui::new();
    assert_eq!(open(&mut menu, &mut ui), Message::SelectTheme(0));
    assert!(menu.swipe(true));
    assert!(matches!(focused(&mut menu, &mut ui), Message::SelectTheme(i) if i > 1));
    assert!(menu.theme.is_none());
    assert!(menu.swipe(false));
    assert_eq!(focused(&mut menu, &mut ui), Message::SelectTheme(0));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut menu, &mut ui), Message::Themes);
    assert!(!menu.swipe(true), "short lists should not change focus");
}

#[test]
fn oversized_collection_keeps_only_default_and_stops_reading() {
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("Theme");
    theme(&default);
    let children = (0..5000).map(|i| {
        assert!(i <= 4096, "read past the overflow entry");
        fs::read_dir(dir.path()).unwrap().next().unwrap()
    });
    let themes = Themes::discover_from(&default, None, children);
    assert_eq!(themes.len(), 2);
}

#[test]
fn capped_theme_discovery_preserves_choices_and_preferences_in_reverse_order() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let collection = base.join("Themes");
    let default = base.join("Theme");
    theme(&collection.join(".hidden"));
    fs::write(collection.join("000-file"), []).unwrap();
    for n in 0..257 {
        fs::create_dir(collection.join(format!("theme-{n:03}"))).unwrap();
    }
    for n in [0, 255, 256] {
        theme(&collection.join(format!("theme-{n:03}")));
    }
    let menu = library(base);
    let discover = |reverse| {
        let mut children: Vec<_> = fs::read_dir(&collection)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        children.sort_by_key(|child| child.file_name());
        if reverse {
            children.reverse();
        }
        Themes::discover_from(
            &default,
            menu.storage.as_ref(),
            children.into_iter().map(Ok),
        )
    };
    let first = discover(false);
    first.remember(1);
    let second = discover(true);
    assert_eq!(second.saved(), first.choice(1));
    for themes in [first, second] {
        assert_eq!(themes.len(), 3);
        assert_eq!(themes.label(Some(1)), "theme-000");
        assert_eq!(themes.label(Some(2)), "theme-255");
    }
}

#[test]
fn inline_theme_replacement_keeps_library_demand_hidden_and_focus_stable() {
    use crate::menu::{Action, MetadataScope};

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    theme(&base.join("Themes/Alpha"));
    theme(&base.join("Themes/Bravo"));
    let mut menu = library(base);
    let mut ui = crate::ui::new();
    menu.transition_view(Action::Authorize(MetadataScope::Library));
    menu.apply(Message::Settings);
    assert_eq!(
        menu.last_metadata.take(),
        Some((MetadataScope::Library, false, vec![]))
    );
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(menu.last_metadata.take(), None);
    menu.apply(Message::Step(0, true));
    assert_eq!(menu.last_metadata.take(), None);
    menu.apply(Message::Themes);
    assert_eq!(focused(&mut menu, &mut ui), Message::SelectTheme(2));
    assert!(menu.navigate(Movement::Left, false));
    menu.set_active(false);
    menu.set_active(true);
    assert_eq!(focused(&mut menu, &mut ui), Message::SelectTheme(1));
    assert_eq!(menu.last_metadata.take(), None);
    menu.set_theme(&base.join("Themes/Alpha"), Settings::default())
        .unwrap();
    assert_eq!(
        menu.last_metadata.take(),
        Some((MetadataScope::Library, true, vec![]))
    );
}
