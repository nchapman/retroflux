use super::*;

const EXTENSIONS: &[&str] = &["chd", "iso", "cue", "m3u", "zip"];

#[test]
fn group_only_eligible_siblings_in_the_same_physical_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let first = root.join("System (first)");
    files(
        &first,
        &["Set.M3U", "Disc 1.CHD", "Disc 2.cue", "Other.iso"],
    );
    files(root, &["System (second)/Disc 1.CHD"]);
    let playlist = "\u{feff}#EXTM3U\r\n\r\nDisc 1.CHD\r\n#comment\r\nDisc 2.cue";
    fs::write(first.join("Set.M3U"), playlist).unwrap();
    fs::write(first.join("map.txt"), "Set.M3U\t01) Bundle").unwrap();
    let entries = read_root(root, EXTENSIONS).unwrap();
    let [Entry::Folder(system)] = entries.as_slice() else {
        panic!()
    };
    let games = system.read(EXTENSIONS).unwrap();
    assert_eq!(names(&games), ["Bundle", "Disc 1", "Other"]);
    let Entry::Game(set) = &games[0] else {
        panic!()
    };
    assert_eq!(set.emulator.as_deref(), Some("first"));
    assert_eq!(set.path, first.join("Set.M3U"));
    assert_eq!(fs::read_to_string(&set.path).unwrap(), playlist);
    assert_eq!(system.read(&["cue", "chd"]).unwrap().len(), 3);
    assert_eq!(system.read(&["m3u", "chd", "iso"]).unwrap().len(), 4);
    fs::write(first.join("map.txt"), "Set.M3U\t.hide").unwrap();
    assert_eq!(system.read(EXTENSIONS).unwrap().len(), 4);
    let paths = [PathBuf::from("System (first)/Disc 1.CHD")];
    assert_eq!(
        crate::collections::favorites(root, &paths, EXTENSIONS).unwrap()[0].path,
        first.join("Disc 1.CHD")
    );
}

#[test]
fn invalid_or_unsafe_playlists_never_partially_hide_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    files(root, &["a.chd", "b.iso", "c.zip", "child/c.iso"]);
    let list = root.join("set.m3u");
    for bad in [
        "missing.chd",
        "c.zip",
        "child/c.iso",
        "../b.iso",
        "/a.chd",
        "C:\\a.chd",
        "set.m3u",
        "https://example.com/a.chd",
        "a.chd\0",
    ] {
        fs::write(&list, format!("a.chd\nb.iso\n{bad}")).unwrap();
        assert_eq!(
            names(&read_root(root, EXTENSIONS).unwrap()),
            ["child", "a", "b", "c", "set"],
            "{bad}"
        );
    }
    for bytes in [
        b"a.chd\na.chd".to_vec(),
        b"a.chd\nb.iso\n\xff".to_vec(),
        format!("a.chd\nb.iso\n#{}", "x".repeat(1024 * 1024)).into_bytes(),
    ] {
        fs::write(&list, bytes).unwrap();
        assert_eq!(read_root(root, EXTENSIONS).unwrap().len(), 5);
    }
}

#[cfg(unix)]
#[test]
fn ignore_symlink_maps_playlists_and_members() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    files(root, &["a.chd", "b.chd"]);
    fs::write(root.join("data"), "a.chd\nb.chd").unwrap();
    fs::write(root.join("mapping"), "a.chd\t.hide").unwrap();
    symlink("mapping", root.join("map.txt")).unwrap();
    symlink("data", root.join("alias.m3u")).unwrap();
    symlink("a.chd", root.join("link.chd")).unwrap();
    fs::write(root.join("set.m3u"), "a.chd\nb.chd\nlink.chd").unwrap();
    assert_eq!(
        names(&read_root(root, EXTENSIONS).unwrap()),
        ["a", "b", "set"]
    );
}
