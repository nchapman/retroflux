use super::*;
use retroflux_library::{Folder, System, systems::SYSTEMS};
use std::collections::HashSet;

fn system_tile(folder: &str) -> (String, SystemIcon) {
    let system = System::new(folder.into(), Default::default());
    let entry = Entry::Folder(Location::Folder(Folder {
        name: system.name.clone(),
        path: system.root.clone(),
        system: system.into(),
        metadata: Default::default(),
        linked_game: None,
    }));
    let item = tile(Some(&entry), 0, None);
    (item.name.into_owned(), item.icon)
}

#[test]
fn master_system_has_its_own_pad_and_readable_name() {
    let (name, icon) = system_tile("MasterSystem");
    assert_eq!(name, "Master System");
    assert_eq!(icon, SystemIcon::MasterSystem);
    assert_eq!(system_tile("mark3").1, icon);
}

#[test]
fn controllers_follow_the_hardware_not_the_emulator() {
    use SystemIcon::*;
    for (id, icon) in [
        ("gamegear", GameGear),
        ("genesis", Genesis),
        ("segacd", Genesis),
        ("megacdjp", Genesis),
        ("sega32xna", Genesis),
        ("saturnjp", Saturn),
        ("n64dd", N64),
        ("sfc", Snes),
        ("psx", PlayStation),
        ("ps2", PlayStation2),
        ("ps3", PlayStation3),
        ("ps4", PlayStation4),
        ("cps2", Arcade),
        ("zxspectrum", Keyboard),
    ] {
        assert_eq!(system_tile(id).1, icon, "{id}");
    }
}

#[test]
fn all_registered_systems_have_distinct_short_names() {
    let mut names = HashSet::new();
    for system in SYSTEMS {
        let (name, _) = system_tile(system.id);
        assert_eq!(compact(system.id), Some(name.as_str()), "{}", system.id);
        assert!(
            !name.is_empty() && names.insert(name.clone()),
            "{}: {name}",
            system.id
        );
    }
}

#[test]
fn custom_folders_keep_their_names_and_a_neutral_pad() {
    assert_eq!(
        system_tile("My own collection"),
        ("My own collection".to_owned(), SystemIcon::Generic)
    );
    assert_eq!(compact("My own collection"), None);
}

#[test]
fn abbreviated_ids_and_regions_get_readable_labels() {
    for (id, expected) in [
        ("astrocde", "Astrocade"),
        ("cdimono1", "CD-i"),
        ("ngpc", "NGP Color"),
        ("pcengine", "PC Engine"),
        ("gamegear", "Game Gear"),
        ("megadrivejp", "Mega Drive JP"),
        ("neogeocd", "Neo Geo CD"),
        ("psvita", "PS Vita"),
        ("wonderswan", "WonderSwan"),
    ] {
        assert_eq!(system_tile(id).0, expected);
    }
}
