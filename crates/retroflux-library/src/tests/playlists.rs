use super::*;

const EXTENSIONS: &[&str] = &["chd", "iso", "cue", "m3u", "zip"];

#[test]
fn only_group_eligible_siblings_even_when_flattening() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = library(
        temp.path(),
        &[
            "Test/Set.M3U",
            "Test/Disc 1.CHD",
            "Test/Disc 2.cue",
            "Test/Other.iso",
            "Test/sub/Disc 1.CHD",
            "Test/flatten.txt",
        ],
    );
    let playlist = "\u{feff}#EXTM3U\r\n\r\nDisc 1.CHD\r\n#comment\r\nDisc 2.cue";
    let path = catalog.root.join("Test/Set.M3U");
    fs::write(&path, playlist).unwrap();
    let root = catalog.read_root(EXTENSIONS).unwrap();
    let read = |extensions: &[&str]| catalog.read_folder(folder(&root[0]), extensions).unwrap();
    assert_eq!(names(&read(EXTENSIONS)), ["Disc 1", "Other", "Set"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), playlist);
    assert_eq!(read(&["cue", "chd"]).len(), 3);
    assert_eq!(read(&["m3u", "chd", "iso"]).len(), 4);
    let paths = [PathBuf::from("Test/Disc 1.CHD")];
    assert_eq!(
        catalog.resolve(&paths, EXTENSIONS, true).unwrap()[0].path,
        catalog.root.join(&paths[0])
    );
}

#[test]
fn invalid_or_unsafe_playlists_never_partially_hide_files() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = library(
        temp.path(),
        &["Test/a.chd", "Test/b.iso", "Test/c.zip", "Test/child/c.iso"],
    );
    let root = catalog.read_root(EXTENSIONS).unwrap();
    let read = || catalog.read_folder(folder(&root[0]), EXTENSIONS).unwrap();
    let list = catalog.root.join("Test/set.m3u");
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
        assert_eq!(names(&read()), ["child", "a", "b", "c", "set"], "{bad}");
    }
    for bytes in [
        b"a.chd\na.chd".to_vec(),
        b"a.chd\nb.iso\n\xff".to_vec(),
        format!("a.chd\nb.iso\n#{}", "x".repeat(1024 * 1024)).into_bytes(),
    ] {
        fs::write(&list, bytes).unwrap();
        assert_eq!(read().len(), 5);
    }
}

#[test]
fn playlists_never_hide_compressed_discs() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = library(
        temp.path(),
        &[
            "Test/a.chd",
            "Test/b.chd.zst",
            "Test/c.chd.zst",
            "Test/d.iso",
        ],
    );
    fs::write(catalog.root.join("Test/set.m3u"), "b.chd.zst\nc.chd.zst").unwrap();
    let root = catalog.read_root(EXTENSIONS).unwrap();
    let entries = catalog.read_folder(folder(&root[0]), EXTENSIONS).unwrap();
    assert_eq!(names(&entries), ["a", "b", "c", "d", "set"]);
}
