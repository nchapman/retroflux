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

#[cfg(unix)]
#[test]
fn an_unreadable_system_does_not_hide_the_others() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "private/B.gb"]);
    let private = catalog.root.join("private");
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o000)).unwrap();
    let hidden = std::fs::read_dir(&private).is_err(); // Not when run as root.
    let systems = catalog.read_root(&["gb"]);
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(systems.unwrap().len(), if hidden { 1 } else { 2 });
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

#[test]
fn folderlink_matches_only_visible_physical_descendants_with_both_filters() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "gb/Outside.gb",
            "gb/Set/Sub/Game.GB",
            "gb/Set/Sub/Hidden.gb",
            "gb/Set/Sub/Game.gbc",
            "gb/Set/Sub/Game.chd",
            "gb/Set/.private/Game.gb",
            "gb/Set/Hidden/Game.gb",
            "gb/Set/Skip/noload.txt",
            "gb/Set/Skip/Game.gb",
            "gb/Set/Folder.gb/Game.gb",
        ],
    );
    let root = catalog.read_root(&["gb"]).unwrap();
    let resolve = |link: &str| {
        gamelist(
            home.path(),
            &format!(
                "<folder><path>./Set</path><folderlink>{link}</folderlink></folder>
                 <folder><path>./Set/Hidden</path><hidden>true</hidden></folder>
                 <game><path>./Set/Sub/Hidden.gb</path><hidden>true</hidden></game>
                 <game><path>./Set/Sub/Game.GB</path><name>Title</name></game>"
            ),
        );
        let fresh = Catalog::new(catalog.root.clone(), ListingOptions::default());
        let entries = fresh.read_folder(folder(&root[0]), &["gb", "chd"]).unwrap();
        folder(&entries[0]).linked_game.clone()
    };
    let game = resolve(r"Sub\Game.GB").unwrap();
    assert_eq!(game.path, catalog.root.join("gb/Set/Sub/Game.GB"));
    assert_eq!(game.name, "Title");
    for invalid in [
        "../Outside.gb",
        r"..\Outside.gb",
        "/Sub/Game.GB",
        "Sub/Hidden.gb",
        "Sub/Game.gbc",
        "Sub/Game.chd",
        ".private/Game.gb",
        "Hidden/Game.gb",
        "Skip/Game.gb",
        "Folder.gb",
        "Missing.gb",
    ] {
        assert!(resolve(invalid).is_none(), "{invalid}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let set = catalog.root.join("gb/Set");
        symlink("Sub", set.join("Alias")).unwrap();
        symlink("../Outside.gb", set.join("Alias.gb")).unwrap();
        assert!(resolve("Alias/Game.GB").is_none());
        assert!(resolve("Alias.gb").is_none());
    }
}

#[test]
fn invalidation_reloads_same_stamp_metadata_across_clones_and_pending_reads() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let reader = catalog.clone();
    let read = || reader.games(&["gb"]).next().unwrap().unwrap().name;
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>Old</name></game>",
    );
    assert_eq!(read(), "Old");
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let stamp = path.metadata().unwrap().modified().unwrap();
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>New</name></game>",
    );
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    assert_eq!(read(), "Old");
    // Simulate a worker finishing an old parse after the browser requests reload.
    let mut cache = reader.cache.lock().unwrap();
    let pending = cache.take().unwrap();
    catalog.invalidate();
    *cache = Some(pending);
    drop(cache);
    assert_eq!(read(), "New");
}

#[test]
fn compressed_games_follow_the_original_format_title_and_artwork() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "gb/Green.gb.ZST",
            "gb/Unnamed.zst",
            "gb/Foreign.nes.zst",
            "gb/Nested.zip.zst",
            "psx/Disc.cue.zst",
        ],
    );
    files(home.path(), &["ES-DE/downloaded_media/gb/covers/Green.png"]);
    for extensions in [&["*"][..], &["gb", "nes", "zip", "cue"]] {
        let games: Vec<_> = catalog.games(extensions).map(Result::unwrap).collect();
        assert_eq!(games.len(), 1, "{games:?}");
        assert_eq!(games[0].name, "Green");
        assert!(games[0].path.ends_with("gb/Green.gb.ZST"));
        assert_eq!(
            games[0].media_path("cover"),
            Some(
                home.path()
                    .join("ES-DE/downloaded_media/gb/covers/Green.png")
            )
        );
    }
}
