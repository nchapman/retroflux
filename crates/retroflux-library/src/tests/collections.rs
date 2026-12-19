use super::files;
use crate::collections::*;
use crate::game;
use std::path::PathBuf;
use std::{fs, io};

#[test]
fn discover_direct_lists_with_shared_aliases_and_natural_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Custom");
    fs::create_dir(&root).unwrap();
    assert!(discover(&root).unwrap().is_empty());
    let lists = dir.path().join("Collections");
    files(
        &lists,
        &[
            "Mix 10.txt",
            "renamed.TXT",
            "hidden.txt",
            ".private.txt",
            "nested.txt/sub.txt",
            "notes.md",
        ],
    );
    fs::write(
        lists.join("map.txt"),
        "renamed.TXT\tmix 2\r\nhidden.txt\t.hidden\r\nmalformed\n",
    )
    .unwrap();
    assert_eq!(
        discover(&root).unwrap(),
        [
            Collection {
                name: "mix 2".into(),
                path: lists.join("renamed.TXT")
            },
            Collection {
                name: "Mix 10".into(),
                path: lists.join("Mix 10.txt")
            },
        ]
    );
}

#[test]
fn preserve_order_and_duplicates_until_a_visible_game_is_aliased() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("My games");
    let lists = dir.path().join("Collections");
    let rom = "Game Boy (gb)/Sub (wrong)/Zèbre, The (USA).ZIP";
    files(&root, &[rom, "Alpha.zip", "Hidden.zip"]);
    files(&lists, &["Mix.txt"]);
    fs::write(
        lists.join("Mix.txt"),
        format!(
            "\r\n/Roms/{rom}\r\n/Roms/Hidden.zip\n/Roms/Missing.zip\n/Roms/Alpha.zip\n/Roms/{rom}"
        ),
    )
    .unwrap();
    let map = lists.join("map.txt");
    let labels = "Mix.txt\tPlaylist\nHidden.zip\t.private\nMissing.zip\tA\nAlpha\tIgnored\n";
    fs::write(&map, labels).unwrap();
    let list = discover(&root).unwrap().pop().unwrap();
    let games = list.read(&root, &["zip"]).unwrap();
    assert_eq!(games.len(), 3);
    assert_eq!(games[0], games[2]);
    assert_eq!(games[0].name, "The Zèbre");
    assert_eq!(games[0].path, root.join(rom));
    assert_eq!(games[0].emulator.as_deref(), Some("gb"));
    assert_eq!(system_label(&root, &games[0]), "Game Boy");
    assert_eq!(games[1].name, "Alpha");
    assert_eq!(games[1].emulator, None);
    assert_eq!(system_label(&root, &games[1]), "");

    fs::write(
        map,
        format!("{labels}Zèbre, The (USA).ZIP\tPart 10, The\r\nAlpha.zip\tThe Part 2 (Demo)\r\n"),
    )
    .unwrap();
    let games = list.read(&root, &["zip"]).unwrap();
    assert_eq!(
        games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["The Part 2 (Demo)", "Part 10, The", "Part 10, The"]
    );
}

#[test]
fn favorites_use_library_labels_without_consulting_collection_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    let paths = [
        "Other (b)/Star (USA).gb",
        "Plain/Sub (wrong)/Part 10.gb",
        "System (a)/Star (USA).gb",
        "Part 2, A.gb",
    ];
    files(&root, &paths);
    files(dir.path(), &["Collections/map.txt"]);
    fs::write(
        dir.path().join("Collections/map.txt"),
        "Star (USA).gb\t.hide",
    )
    .unwrap();
    let games = favorites(&root, &paths.map(PathBuf::from), &["GB"]).unwrap();
    assert_eq!(
        games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["A Part 2", "Part 10", "Star (a)", "Star (b)"]
    );
    assert_eq!(games[1].emulator, None);
    assert_eq!(system_label(&root, &games[1]), "Plain");
}

#[test]
fn listed_games_snapshot_visible_system_aliases_for_merged_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    let paths = [
        "02) Pocket (first)/Sub/Zoo.gb",
        "Other (second)/Ant.gb",
        "03) Private (third)/Bee.gb",
    ];
    files(&root, &paths);
    fs::write(
        root.join("map.txt"),
        "02) Pocket (first)\t10) Handheld (Classic)\nOther (second)\t1) Handheld (Classic)\n03) Private (third)\t.hide",
    )
    .unwrap();
    let entries = crate::read_root(&root, &[]).unwrap();
    let [crate::Entry::Folder(folder)] = entries.as_slice() else {
        panic!("expected one merged folder");
    };
    assert_eq!(folder.name, "Handheld (Classic)");
    assert_eq!(folder.sources.len(), 2);
    let lists = dir.path().join("Collections");
    files(&lists, &["Mix.txt"]);
    fs::write(
        lists.join("Mix.txt"),
        paths.map(|p| format!("/Roms/{p}\n")).concat(),
    )
    .unwrap();
    let list = discover(&root).unwrap().pop().unwrap();
    let targets = paths.map(PathBuf::from);
    let recent = recent(&root, &targets, &["gb"]).unwrap();
    let favorites = favorites(&root, &targets, &["gb"]).unwrap();
    let collection = list.read(&root, &["gb"]).unwrap();
    fs::remove_file(root.join("map.txt")).unwrap();

    assert_eq!(collection, recent);
    assert_eq!(
        favorites,
        [recent[1].clone(), recent[2].clone(), recent[0].clone()]
    );
    for ((game, path), (hint, label)) in recent.iter().zip(paths).zip([
        ("first", folder.name.as_str()),
        ("second", folder.name.as_str()),
        ("third", "Private"),
    ]) {
        assert_eq!(game.path, root.join(path));
        assert_eq!(game.emulator.as_deref(), Some(hint));
        assert_eq!(system_label(&root, game), label);
    }
}

#[test]
fn both_views_skip_invalid_or_ineligible_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    let paths = [
        ".dot.zip",
        ".dir/a.zip",
        "off.disabled/a.zip",
        "__MACOSX/a.zip",
        "app.pak/a.zip",
        "other.PAK",
        "core.so",
        "core.DLL",
        "core.dylib",
        "art.png",
        "dir.zip/inside.zip",
        "ok.zip",
    ];
    files(&root, &paths);
    files(dir.path(), &["outside.zip", "Collections/list.txt"]);
    let mut targets = paths.map(PathBuf::from).to_vec();
    targets.extend(
        [
            "missing.zip",
            "../outside.zip",
            "dir.zip/../ok.zip",
            "dir.zip",
            "ok.zip/sub.zip",
            "ok.zip/",
            "ok.zip/.",
            "/Roms/ok.zip",
        ]
        .map(PathBuf::from),
    );
    targets.push(root.join("ok.zip"));
    targets.push(format!("{}.zip", "z".repeat(5000)).into());
    let mut text = String::from("ok.zip\n/Other/ok.zip\n");
    for path in &targets {
        text.push_str(&format!("/Roms/{}\n", path.display()));
    }
    fs::write(dir.path().join("Collections/list.txt"), text).unwrap();
    let extensions = ["zip", "pak", "so", "dll", "dylib"];
    let list = discover(&root).unwrap().pop().unwrap();
    let expected = [
        game(root.join("dir.zip/inside.zip"), None),
        game(root.join("ok.zip"), None),
    ];
    assert_eq!(list.read(&root, &extensions).unwrap(), expected);
    assert_eq!(favorites(&root, &targets, &extensions).unwrap(), expected);
}

#[cfg(unix)]
#[test]
fn reject_symlinks_at_each_level_and_special_files() {
    use std::os::unix::{fs::symlink, net::UnixListener};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    let lists = dir.path().join("Collections");
    files(&root, &["sub/a.zip"]);
    files(&lists, &["list.txt"]);
    symlink(root.join("sub"), root.join("alias")).unwrap();
    symlink(root.join("sub/a.zip"), root.join("link.zip")).unwrap();
    let _socket = UnixListener::bind(root.join("special.zip")).unwrap();
    let _special = UnixListener::bind(lists.join("special.txt")).unwrap();
    let list = lists.join("list.txt");
    fs::write(
        &list,
        "/Roms/alias/a.zip\n/Roms/link.zip\n/Roms/special.zip",
    )
    .unwrap();
    symlink(&list, lists.join("alias.txt")).unwrap();
    symlink(&list, lists.join("map.txt")).unwrap();
    let paths = ["alias/a.zip", "link.zip", "special.zip"].map(PathBuf::from);
    assert!(favorites(&root, &paths, &["zip"]).unwrap().is_empty());
    let found = discover(&root).unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].read(&root, &["zip"]).unwrap().is_empty());
    fs::remove_file(&list).unwrap();
    symlink(root.join("sub/a.zip"), &list).unwrap();
    assert!(found[0].read(&root, &["zip"]).is_err());
    fs::rename(&lists, dir.path().join("other")).unwrap();
    symlink(dir.path().join("other"), &lists).unwrap();
    assert!(discover(&root).unwrap().is_empty());
    assert!(found[0].read(&root, &["zip"]).is_err());
}

#[test]
fn bound_text_and_reject_invalid_utf8_and_forged_lists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    files(dir.path(), &["Roms/other.txt", "Collections/list.txt"]);
    let mut list = discover(&root).unwrap().pop().unwrap();
    for bytes in [vec![0xff], vec![b' '; 1024 * 1024 + 1]] {
        fs::write(&list.path, bytes).unwrap();
        assert_eq!(
            list.read(&root, &[]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    list.path = root.join("other.txt");
    assert!(list.read(&root, &[]).is_err());
    fs::write(
        dir.path().join("Collections/map.txt"),
        vec![b' '; 1024 * 1024 + 1],
    )
    .unwrap();
    assert_eq!(
        discover(&root).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn recent_retains_order_and_duplicates_with_the_same_local_aliases_as_favorites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let system = "01) Console (core)";
    files(&root.join(system), &["game.gb", "hidden.gb"]);
    files(root, &["02) Zoo.gb"]);
    fs::write(
        root.join(system).join("map.txt"),
        "game.gb\t01) Last, The\nhidden.gb\t.hidden",
    )
    .unwrap();
    let paths = [
        "02) Zoo.gb",
        "01) Console (core)/hidden.gb",
        "missing.gb",
        "../escape.gb",
        "01) Console (core)/game.gb",
        "02) Zoo.gb",
    ]
    .map(PathBuf::from);
    let games = recent(root, &paths, &["gb"]).unwrap();
    assert_eq!(
        games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["Zoo", "Last, The", "Zoo"]
    );
    assert_eq!(games[1].emulator.as_deref(), Some("core"));
    assert_eq!(system_label(root, &games[1]), "Console");
    assert_eq!(
        favorites(root, &paths, &["gb"]).unwrap(),
        [games[1].clone(), games[0].clone(), games[2].clone()]
    );
}

#[test]
fn collection_prefixes_sort_before_display_and_shared_aliases_remain_independent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Roms");
    let lists = dir.path().join("Collections");
    files(&root, &["2) Zoo.gb", "10) Ant.gb"]);
    fs::write(root.join("map.txt"), "2) Zoo.gb\t.hidden").unwrap();
    files(&lists, &["10) Ant.txt", "2) Zoo.txt", "Extra.txt"]);
    fs::write(
        lists.join("2) Zoo.txt"),
        "/Roms/10) Ant.gb\n/Roms/2) Zoo.gb",
    )
    .unwrap();
    fs::write(lists.join("map.txt"), "Extra.txt\t03) Zoo").unwrap();
    let found = discover(&root).unwrap();
    assert_eq!(
        found.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["Zoo", "Zoo #2", "Ant"]
    );
    assert_eq!(found[0].read(&root, &["gb"]).unwrap()[0].name, "Ant");
    fs::write(lists.join("map.txt"), "2) Zoo.gb\t1) Zebras").unwrap();
    assert_eq!(found[0].read(&root, &["gb"]).unwrap()[0].name, "Zebras");
}

#[test]
fn recent_order_does_not_reassign_collision_suffixes() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["z.gb", "a.gb", "z.gb"];
    files(dir.path(), &paths);
    fs::write(dir.path().join("map.txt"), "z.gb\tShared\na.gb\tShared").unwrap();
    let paths = paths.map(PathBuf::from);
    let games = recent(dir.path(), &paths, &["gb"]).unwrap();
    assert_eq!(games[0].name, "Shared [gb]");
    assert_eq!(games[1].name, "Shared");
    assert_eq!(games[2], games[0]);
}
