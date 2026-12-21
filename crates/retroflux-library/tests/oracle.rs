//! Differential against the pinned ES-DE gamelist parser and FileData methods.
//! Run with ESDE and PUGIXML pointing to checkouts via tools/library-oracle/check.sh.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::{env, fs};

use retroflux_library::{Catalog, Entry, ListingOptions};

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn differential() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let root = home.join("ROMs");
    let system = root.join("nes");
    let list = home.join("ES-DE/gamelists/nes/gamelist.xml");
    let media = home.join("ES-DE/downloaded_media/nes");
    // Only empty placeholders. Both implementations see the same paths and XML.
    for file in [
        "Plain (EU) [b].nes",
        "Hidden.nes",
        "Set/Dots.v2 (USA) [!].nes",
    ] {
        write(&system.join(file), "");
    }
    write(
        &list,
        r#"<?xml version="1.0"?>
<alternativeEmulator/>
<gameList>
  <folder><path>./Set</path><name>Nested</name><folderlink>Dots.v2 (USA) [!].nes</folderlink></folder>
  <game><path>./Hidden.nes</path><hidden>true</hidden></game>
  <game><path>./Missing.nes</path></game>
  <game><path>./Plain (EU) [b].nes</path><name/></game>
  <game><path>./Set/Dots.v2 (USA) [!].nes</path>
    <name>Étoile &amp; &#x2605;</name><name>ignored</name><sortname>Star</sortname>
    <desc><![CDATA[A < B
second line]]></desc><developer/><developer>ignored</developer>
    <players>1-4</players><rating>0.80</rating><favorite>true</favorite>
    <hidden>True</hidden><releasedate>19920229T000000</releasedate>
    <playcount>007</playcount><lastplayed>20240101T120000</lastplayed>
  </game>
</gameList>"#,
    );
    for dir in [
        "covers",
        "backcovers",
        "3dboxes",
        "fanart",
        "marquees",
        "physicalmedia",
        "miximages",
        "screenshots",
        "titlescreens",
        "custom",
    ] {
        write(&media.join(dir).join("Set/Dots.v2 (USA) [!].webp"), "");
    }
    for file in [
        "covers/Set/Dots.v2 (USA) [!].jpg",
        "covers/Set/Dots.v2 (USA) [!].png",
        "screenshots/Set/Dots.v2 (USA) [!].jpg",
        "videos/Set/Dots.v2 (USA) [!].m4v",
        "videos/Plain (EU) [b].webm",
        "videos/Plain (EU) [b].mkv",
        "manuals/Plain (EU) [b].pdf",
        "covers/Plain (EU) [b].jpeg",
    ] {
        write(&media.join(file), "");
    }

    let output = Command::new(env::var_os("ESDE_LIBRARY_ORACLE").unwrap())
        .env("HOME", home)
        .env_remove("ESDE_APPDATA_DIR")
        .arg(&system)
        .arg(&list)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let catalog = Catalog::new(root, ListingOptions::default());
    let roots = catalog.read_root(&["nes"]).unwrap();
    let [Entry::Folder(folder)] = roots.as_slice() else {
        panic!("expected a single system, found {roots:?}");
    };
    let mut pending = catalog.read_folder(folder, &["nes"]).unwrap();
    let mut entries = BTreeMap::new();
    while let Some(entry) = pending.pop() {
        let path = match &entry {
            Entry::Folder(folder) => {
                pending.extend(catalog.read_folder(folder, &["nes"]).unwrap());
                &folder.path
            }
            Entry::Game(game) => &game.path,
        };
        assert!(entries.insert(path.clone(), entry).is_none());
    }
    let reference = String::from_utf8(output.stdout).unwrap();
    let mut fields = reference.split_terminator('\0');
    let mut paths = BTreeSet::new();
    let mut count = 0;
    while let Some(path) = fields.next() {
        let path = Path::new(path);
        let key = fields.next().unwrap();
        let expected = fields.next().unwrap();
        paths.insert(path);
        let actual = match (&entries[path], key) {
            // ES-DE stores the display fallback in metadata; Rust keeps it on the entry.
            (entry, "name") => entry.name().to_owned(),
            (Entry::Folder(folder), _) => folder.metadata.get(key).unwrap().to_owned(),
            (Entry::Game(game), "sort") => game.sort_title().to_owned(),
            (Entry::Game(game), _) if let Some(kind) = key.strip_prefix("media/") => game
                .media_path(kind)
                .map(|path| path.into_os_string().into_string().unwrap())
                .unwrap_or_default(),
            (Entry::Game(game), _) => game.metadata.get(key).unwrap().to_owned(),
        };
        assert_eq!(actual, expected, "{}: {key}", path.display());
        count += 1;
    }
    assert_eq!(paths.len(), 3);
    assert!(paths.into_iter().eq(entries.keys().map(|p| p.as_path())));
    eprintln!(
        "Matched {count} ES-DE fields across {} entries",
        entries.len()
    );
}
