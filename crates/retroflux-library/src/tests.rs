mod collections;
mod playlists;

use std::fs;

use super::*;

fn files(root: &Path, paths: &[&str]) {
    for path in paths {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(Entry::name).collect()
}

#[test]
fn discover_one_level_without_opening_archives_or_showing_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    files(
        dir.path(),
        &[
            "System 10/Nested/Game.gb",
            "system 2/Test.GB",
            "Beta (not an id)/Notes.txt",
            "Item 10.ZIP",
            "item 2 (USA).zip",
            "Item 123456789012345678901234567890.zip",
            "Item 1.zip.disabled",
            "Disabled.disabled/Game.gb",
            ".cache/Game.gb",
            "__MACOSX/X.zip",
            ".DS_Store",
            "._Item.zip",
            "Art.png",
            "LICENSE",
            "save.srm",
        ],
    );
    let entries = read_root(dir.path(), &["gb", "zip"]).unwrap();
    assert_eq!(
        names(&entries),
        [
            "Beta (not an id)",
            "system 2",
            "System 10",
            "item 2",
            "Item 10",
            "Item 123456789012345678901234567890"
        ]
    );
    assert_eq!(read_root(dir.path(), &[]).unwrap().len(), 3);
    let Entry::Game(game) = &entries[3] else {
        panic!()
    };
    assert_eq!(game.path, dir.path().join("item 2 (USA).zip"));
    assert_eq!(game.emulator, None);
}

#[test]
fn merged_systems_preserve_each_hint_through_same_named_subfolders() {
    let dir = tempfile::tempdir().unwrap();
    files(
        dir.path(),
        &[
            "Pocket (first)/Homebrew (test)/Moon (USA).gb",
            "Pocket (second_core)/Homebrew (test)/Moon (Japan).gb",
            "Pocket (first)/Homebrew (test)/Solo.gb",
        ],
    );
    let entries = read_root(dir.path(), &["gb"]).unwrap();
    let [Entry::Folder(pocket)] = entries.as_slice() else {
        panic!()
    };
    assert_eq!(pocket.name, "Pocket");
    assert_eq!(pocket.sources.len(), 2);
    let children = pocket.read(&["gb"]).unwrap();
    let [Entry::Folder(homebrew)] = children.as_slice() else {
        panic!()
    };
    assert_eq!(homebrew.name, "Homebrew (test)");
    let games = homebrew.read(&["GB"]).unwrap();
    assert_eq!(
        names(&games),
        ["Moon (Japan) (second_core)", "Moon (USA) (first)", "Solo"]
    );
    let Entry::Game(game) = &games[0] else {
        panic!()
    };
    assert_eq!(game.emulator.as_deref(), Some("second_core"));
    assert!(
        game.path
            .ends_with("Pocket (second_core)/Homebrew (test)/Moon (Japan).gb")
    );
}

#[test]
fn game_articles_read_naturally_but_do_not_control_order() {
    let dir = tempfile::tempdir().unwrap();
    files(
        dir.path(),
        &[
            "Adventure, an (USA).gb",
            "Atlas, The - Book 10 (World).gb",
            "The Atlas - Book 2.gb",
            "Bird, A [!].gb",
            "City, Antonio.gb",
            "a Forest.gb",
            "Garden.gb",
            "Étoile, THE.gb",
        ],
    );
    let entries = read_root(dir.path(), &["gb"]).unwrap();
    assert_eq!(
        names(&entries),
        [
            "An Adventure",
            "The Atlas - Book 2",
            "The Atlas - Book 10",
            "A Bird",
            "City, Antonio",
            "a Forest",
            "Garden",
            "The Étoile",
        ]
    );
    let Entry::Game(game) = &entries[2] else {
        panic!()
    };
    assert_eq!(
        game.path,
        dir.path().join("Atlas, The - Book 10 (World).gb")
    );
}

#[test]
fn article_variants_keep_distinguishing_tags_in_the_same_title_group() {
    let dir = tempfile::tempdir().unwrap();
    files(dir.path(), &["Moon, The (USA).gb", "The Moon (Japan).gb"]);
    let entries = read_root(dir.path(), &["gb"]).unwrap();
    assert_eq!(names(&entries), ["The Moon (Japan)", "The Moon (USA)"]);
}

#[test]
fn suffixes_only_reveal_distinctions_and_never_hide_a_file() {
    let dir = tempfile::tempdir().unwrap();
    files(
        dir.path(),
        &[
            "Star (USA) (Disc 10).chd",
            "Star (USA) (Disc 2).chd",
            "Star (USA).chd",
            "Star (USA).zip",
            "Space (The Game) Returns [!].gb",
            "[Only].gb",
            "Open (Demo.gb",
        ],
    );
    let entries = read_root(dir.path(), &["chd", "zip", "gb"]).unwrap();
    assert_eq!(
        names(&entries),
        [
            "[Only]",
            "Open (Demo",
            "Space (The Game) Returns",
            "Star",
            "Star (Disc 2)",
            "Star (Disc 10)",
            "Star [zip]"
        ]
    );
    assert_eq!(
        entries,
        read_root(dir.path(), &["zip", "gb", "chd"]).unwrap()
    );
}

#[test]
fn explicit_source_can_be_empty_change_or_disappear() {
    let dir = tempfile::tempdir().unwrap();
    let source = Source {
        path: dir.path().to_owned(),
        emulator: Some("my-core".into()),
    };
    let folder = Folder {
        name: "Arcade".into(),
        sources: vec![source],
    };
    assert!(folder.read(&["zip"]).unwrap().is_empty());
    files(dir.path(), &["game.zip"]);
    let entries = folder.read(&["zip"]).unwrap();
    let [Entry::Game(game)] = entries.as_slice() else {
        panic!()
    };
    assert_eq!(game.emulator.as_deref(), Some("my-core"));
    drop(dir);
    assert_eq!(
        folder.read(&["zip"]).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[cfg(unix)]
#[test]
fn skip_symlinks_to_games_and_directories() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.gb");
    fs::write(&path, []).unwrap();
    symlink(&path, dir.path().join("link.gb")).unwrap();
    symlink(dir.path(), dir.path().join("loop")).unwrap();
    assert_eq!(
        read_root(dir.path(), &["gb"]).unwrap(),
        [Entry::Game(game(path, None))]
    );
}

// Apple filesystems reject invalid UTF-8 before discovery can read it.
#[cfg(all(unix, not(target_vendor = "apple")))]
#[test]
fn keep_non_unicode_paths_distinct() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join(std::ffi::OsStr::from_bytes(b"One\xff.gb"));
    let second = dir.path().join(std::ffi::OsStr::from_bytes(b"One\xfe.gb"));
    fs::write(&first, []).unwrap();
    fs::write(&second, []).unwrap();
    let entries = read_root(dir.path(), &["gb"]).unwrap();
    let [Entry::Game(a), Entry::Game(b)] = entries.as_slice() else {
        panic!()
    };
    assert_ne!(a.name, b.name);
    assert_eq!((&a.path, &b.path), (&second, &first));
}

#[test]
fn maps_and_numbers_order_display_labels_without_changing_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    files(
        root,
        &[
            "A (one)/Sub/Z.gb",
            "10) Beta (two)/X.gb",
            "Hidden/Y.gb",
            "2) Zoo, The (USA).gb",
            "10) Bird.gb",
            "raw.gb",
            "hide.gb",
        ],
    );
    fs::write(
        root.join("map.txt"),
        "A (one)\t01) Zoo (other)\r\nHidden\t.hide\nraw.gb\t1) Label, The (USA)\nhide.gb\t.hide\n",
    )
    .unwrap();
    fs::write(root.join("A (one)/map.txt"), "Sub\t02) Favorites").unwrap();
    fs::write(root.join("A (one)/Sub/map.txt"), "Z.gb\t1) Final").unwrap();
    let entries = read_root(root, &["gb", "txt"]).unwrap();
    assert_eq!(
        names(&entries),
        ["Zoo (other)", "Beta", "Label, The (USA)", "The Zoo", "Bird"]
    );
    let Entry::Folder(system) = &entries[0] else {
        panic!()
    };
    let children = system.read(&["gb"]).unwrap();
    assert_eq!(names(&children), ["Favorites"]);
    let Entry::Folder(sub) = &children[0] else {
        panic!()
    };
    let games = sub.read(&["gb"]).unwrap();
    let [Entry::Game(game)] = games.as_slice() else {
        panic!()
    };
    assert_eq!(game.name, "Final");
    assert_eq!(game.path, root.join("A (one)/Sub/Z.gb"));
    assert_eq!(game.emulator.as_deref(), Some("one"));
}

#[test]
fn alias_and_prefix_collisions_keep_distinct_paths() {
    let dir = tempfile::tempdir().unwrap();
    files(
        dir.path(),
        &["2) Moon.gb", "1) Moon.gb", "z.gb", "3)No space.gb"],
    );
    fs::write(dir.path().join("map.txt"), "z.gb\tMoon").unwrap();
    let entries = read_root(dir.path(), &["gb"]).unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(
        names(&entries)
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    assert_eq!(entries[2].name(), "3)No space");
    assert_eq!(entries[3].name(), "Moon");
}

#[test]
fn merged_aliases_use_earliest_position_and_independent_maps() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    files(
        root,
        &[
            "10) Pocket (a)/same.gb",
            "Z (b)/same.gb",
            "5) Arcade/test.zip",
        ],
    );
    fs::write(root.join("map.txt"), "Z (b)\t01) Pocket").unwrap();
    fs::write(root.join("Z (b)/map.txt"), "same.gb\tAlias").unwrap();
    fs::write(root.join("10) Pocket (a)/map.txt"), [0xff]).unwrap();
    let entries = read_root(root, &[]).unwrap();
    assert_eq!(names(&entries), ["Pocket", "Arcade"]);
    let Entry::Folder(pocket) = &entries[0] else {
        panic!()
    };
    assert_eq!(names(&pocket.read(&["gb"]).unwrap()), ["Alias", "same"]);
}
