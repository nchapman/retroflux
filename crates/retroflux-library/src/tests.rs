use super::*;

mod collections;
mod edits;
mod playlists;

fn files(root: &Path, paths: &[&str]) {
    for name in paths {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(Entry::name).collect()
}

fn folder(entry: &Entry) -> &Folder {
    let Entry::Folder(folder) = entry else {
        panic!("expected folder")
    };
    folder
}

fn library(home: &Path, paths: &[&str]) -> Catalog {
    let root = home.join("ROMs");
    files(&root, paths);
    Catalog::new(root, ListingOptions::default())
}

fn gamelist(home: &Path, fields: &str) {
    let dir = home.join("ES-DE/gamelists/gb");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("gamelist.xml"),
        format!("<gameList>{fields}</gameList>"),
    )
    .unwrap();
}

#[test]
fn system_ids_are_not_inferred_from_punctuation_or_ordering_hints() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "loose.gb",
            "gb/Foreign.nes",
            "gb/02) Green (Japan).GB",
            "nes/Only.gb",
            "Pocket (gb)/B.gb",
            "Pocket (alt)/A.gb",
            "empty/systeminfo.txt",
            "skip/noload.txt",
            "skip/A.gb",
            ".private/A.gb",
        ],
    );
    let root = catalog.read_root(&["gb"]).unwrap();
    assert_eq!(
        names(&root),
        ["Nintendo Game Boy", "Pocket (alt)", "Pocket (gb)"]
    );
    assert_eq!(folder(&root[2]).system.id, "Pocket (gb)");
    let games = catalog.read_folder(folder(&root[0]), &["*"]).unwrap();
    assert_eq!(names(&games), ["02) Green (Japan)"]);
    assert!(catalog.read_root(&["nes"]).unwrap().is_empty());
}

#[test]
fn root_discovery_is_independent_of_xml_and_refreshes_changes_on_open() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Green.gb", "gb/Red.gb"]);
    gamelist(home.path(), "<broken>");
    let root = catalog.read_root(&["gb"]).unwrap();
    let read = || catalog.read_folder(folder(&root[0]), &["gb"]);
    assert_eq!(read().unwrap_err().kind(), io::ErrorKind::InvalidData);
    gamelist(
        home.path(),
        "<game><path>./Red.gb</path><sortname>A</sortname><name>Ruby</name></game>",
    );
    assert_eq!(names(&read().unwrap()), ["Ruby", "Green"]);
    gamelist(
        home.path(),
        "<game><path>./Red.gb</path><hidden>true</hidden></game>",
    );
    assert_eq!(names(&read().unwrap()), ["Green"]);
}

#[test]
fn unlisted_folders_have_folder_defaults_instead_of_game_defaults() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Series/A.gb"]);
    let systems = catalog.read_root(&["gb"]).unwrap();
    let children = catalog.read_folder(folder(&systems[0]), &["gb"]).unwrap();
    for entry in [&systems[0], &children[0]] {
        assert_eq!(folder(entry).metadata.get("folderlink"), Some(""));
        assert_eq!(folder(entry).metadata.get("playcount"), None);
    }
}

#[test]
fn flatten_preserves_physical_identity_and_applies_folder_visibility() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "gb/A/One.gb",
            "gb/B/One.gb",
            "gb/C/One.gb",
            "gb/C/noload.txt",
            "gb/.dot/Game.gb",
        ],
    );
    gamelist(
        home.path(),
        "<folder><path>./A</path><name>Shelf</name></folder>
        <folder><path>./B</path><hidden>true</hidden></folder>
        <game><path>./A/One.gb</path><name>Uno</name></game>",
    );
    let root = catalog.read_root(&["gb"]).unwrap();
    let read = || catalog.read_folder(folder(&root[0]), &["gb"]).unwrap();
    assert_eq!(names(&read()), ["Shelf"]);
    files(&catalog.root, &["gb/flatten.txt"]);
    let games = read();
    assert_eq!(names(&games), ["Uno"]);
    let Entry::Game(game) = &games[0] else {
        panic!()
    };
    assert_eq!(game.path, catalog.root.join("gb/A/One.gb"));
}

#[test]
fn custom_data_directory_is_used_for_metadata_and_media() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("profile");
    files(
        &data,
        &[
            "downloaded_media/gb/covers/A.png",
            "gamelists/gb/gamelist.xml",
        ],
    );
    fs::write(
        data.join("gamelists/gb/gamelist.xml"),
        "<gameList><game><path>./A.gb</path><name>Apple</name></game></gameList>",
    )
    .unwrap();
    let root = home.path().join("games");
    files(&root, &["gb/A.gb"]);
    let catalog = Catalog::new(
        root,
        ListingOptions {
            data_dir: Some(data.clone()),
            ..Default::default()
        },
    );
    let roots = catalog.read_root(&["gb"]).unwrap();
    let games = catalog.read_folder(folder(&roots[0]), &["gb"]).unwrap();
    let Entry::Game(game) = &games[0] else {
        panic!()
    };
    assert_eq!(game.name, "Apple");
    assert_eq!(
        game.media_path("cover"),
        Some(data.join("downloaded_media/gb/covers/A.png"))
    );
}
