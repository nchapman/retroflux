//! Differential against ES-DE 0b2897d discovery, gamelist parsing, sorting and media.
//! Run with ESDE and PUGIXML pointing to checkouts via tools/library-oracle/check.sh.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

use retroflux_library::{Catalog, Entry, Folder, ListingOptions};

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn walk(catalog: &Catalog, folder: &Folder, entries: &mut Vec<Entry>) {
    for entry in catalog.read_folder(folder, &["*"]).unwrap() {
        entries.push(entry.clone());
        if let Entry::Folder(child) = entry {
            walk(catalog, &child, entries);
        }
    }
}

fn compare(id: &str, files: &[&str], xml: &str, media: &[&str], visible: usize) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let root = home.join("ROMs");
    let system = root.join(id);
    let data = home.join("ES-DE");
    // Empty placeholders only. Nominate every path, including invisible files.
    let mut nominations = String::new();
    for file in files {
        write(&system.join(file), "");
        nominations.push_str(&format!("%ROMPATH%/{id}/{file}\n"));
    }
    write(&data.join("collections/custom-All.cfg"), &nominations);
    if !xml.is_empty() {
        write(&data.join("gamelists").join(id).join("gamelist.xml"), xml);
    }
    for file in media {
        write(&data.join("downloaded_media").join(id).join(file), "");
    }

    let output = Command::new(env::var_os("ESDE_LIBRARY_ORACLE").unwrap())
        .env("HOME", home)
        .env_remove("ESDE_APPDATA_DIR")
        .arg(env::var_os("ESDE_LIBRARY_SYSTEMS").unwrap())
        .arg(id)
        .arg(&system)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{id}: {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let catalog = Catalog::new(root, ListingOptions::default());
    let roots = catalog.read_root(&["*"]).unwrap();
    let [Entry::Folder(folder)] = roots.as_slice() else {
        panic!("expected {id}, found {roots:?}");
    };
    let mut entries = Vec::new();
    walk(&catalog, folder, &mut entries);
    assert_eq!(entries.len(), visible, "{id}: {entries:?}");

    // Compare eligibility against FileData::getCountAsGame and the totals from
    // FileData::sort. The headless host doesn't run CollectionSystemsManager.
    let lists = catalog.discover_collections().unwrap();
    let games = catalog.read_collection(&lists[0], &["*"]).unwrap();
    let eligible = games.iter().map(|g| &g.path).collect::<BTreeSet<_>>();
    let favorites = catalog.favorites(&["*"]).unwrap();
    assert!(
        favorites
            .iter()
            .all(|game| eligible.contains(&game.path) && game.is_favorite())
    );
    let reference = String::from_utf8(output.stdout).unwrap();
    let mut fields = reference.split_terminator('\0');
    for (key, total) in [("games", games.len()), ("favorites", favorites.len())] {
        assert_eq!(Path::new(fields.next().unwrap()), system);
        assert_eq!(fields.next().unwrap(), key);
        assert_eq!(fields.next().unwrap(), total.to_string(), "{id}: {key}");
    }
    let mut ordered = entries.iter();
    let mut current = None;
    let mut count = 0;
    while let Some(path) = fields.next() {
        let path = Path::new(path);
        let key = fields.next().unwrap();
        let expected = fields.next().unwrap();
        if key == "type" {
            current = ordered.next();
        }
        let entry = current.unwrap_or_else(|| panic!("unexpected ES-DE entry {path:?}"));
        let (actual_path, kind, metadata) = match entry {
            Entry::Game(game) => (&game.path, "game", &game.metadata),
            Entry::Folder(folder) => (&folder.path, "folder", &folder.metadata),
        };
        assert_eq!(actual_path, path, "{id}: visibility or sorted order");
        let actual = match (entry, key) {
            (_, "type") => kind.to_owned(),
            // ES-DE stores the display fallback in metadata; Rust keeps it on the entry.
            (_, "name") => entry.name().to_owned(),
            (_, _) if let Some(flag) = key.strip_prefix("flag/") => metadata.flag(flag).to_string(),
            (Entry::Game(game), "count") => eligible.contains(&game.path).to_string(),
            (Entry::Game(game), "sort") => game.sort_title().to_owned(),
            (_, _) if let Some(kind) = key.strip_prefix("media/") => match entry {
                Entry::Game(game) => game.media(kind),
                Entry::Folder(folder) => folder.media(kind),
            }
            .and_then(|media| media.resolve())
            .map(|path| path.into_os_string().into_string().unwrap())
            .unwrap_or_default(),
            _ => metadata.get(key).unwrap().to_owned(),
        };
        assert_eq!(actual, expected, "{}: {key}", path.display());
        count += 1;
    }
    assert_eq!(ordered.len(), 0, "{id}: unmatched Retroflux entries");
    eprintln!("{id}: matched {count} ES-DE fields across {visible} sorted entries");
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn metadata_visibility_and_media() {
    compare(
        "nes",
        &[
            "Plain (EU) [b].nes",
            "Hidden.nes",
            "Set/Dots.v2 (USA) [!].nes",
            "Set/R & D/Alpha.NES",
            "Box.fds",
            "Title.unf",
            "zeta.zip",
            "Other/unlisted.nes",
            "Hidden folder/Game.nes",
            ".dot.nes",
            ".invisible/Test.nes",
            "wrong.gb",
            "Disabled/noload.txt",
            "Disabled/skip.nes",
        ],
        r#"<?xml version="1.0"?>
<alternativeEmulator/>
<gameList>
  <folder><path>./Set</path><name>Nested</name><folderlink>Dots.v2 (USA) [!].nes</folderlink>
    <favorite>true</favorite><nomultiscrape>true</nomultiscrape></folder>
  <folder><path>./Hidden folder</path><hidden>true</hidden></folder>
  <game><path>./Hidden folder/Game.nes</path><favorite>true</favorite></game>
  <game><path>./Hidden.nes</path><hidden>true</hidden><favorite>true</favorite></game>
  <game><path>./.dot.nes</path></game>
  <game><path>./.invisible/Test.nes</path></game>
  <game><path>./Disabled/skip.nes</path></game>
  <game><path>./wrong.gb</path></game>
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
  <game>
    <path>./Set/R &amp; D/Alpha.NES</path>
    <name>  Research &quot;A&quot; &apos;B&apos; &#38; C  </name>
    <desc>
      <![CDATA[ <tag> &amp; ]]>
    </desc>
    <publisher>   </publisher><genre>Action &gt; Arcade</genre>
    <controller>gamepad</controller><kidgame>true</kidgame><completed>true</completed>
    <broken>true</broken><nomultiscrape>true</nomultiscrape><hidemetadata>true</hidemetadata>
    <screen>2</screen><altemulator>Other</altemulator><playtime>012345</playtime>
  </game>
  <game><path>./Box.fds</path><name>Zebra</name><sortname>aardvark</sortname>
    <collectionsortname>Zulu</collectionsortname><favorite>TRUE</favorite></game>
  <game><path>./Title.unf</path><name>beta</name><favorite> true </favorite></game>
</gameList>"#,
        &[
            "covers/Set/Dots.v2 (USA) [!].webp",
            "covers/Set.png",
            "screenshots/Set/R & D.jpg",
            "backcovers/Set/Dots.v2 (USA) [!].webp",
            "3dboxes/Set/Dots.v2 (USA) [!].webp",
            "fanart/Set/Dots.v2 (USA) [!].webp",
            "marquees/Set/Dots.v2 (USA) [!].webp",
            "physicalmedia/Set/Dots.v2 (USA) [!].webp",
            "miximages/Set/Dots.v2 (USA) [!].webp",
            "screenshots/Set/Dots.v2 (USA) [!].webp",
            "titlescreens/Set/Dots.v2 (USA) [!].webp",
            "custom/Set/Dots.v2 (USA) [!].webp",
            "covers/Set/Dots.v2 (USA) [!].jpg",
            "covers/Set/Dots.v2 (USA) [!].png",
            "screenshots/Set/Dots.v2 (USA) [!].jpg",
            "videos/Set/Dots.v2 (USA) [!].m4v",
            "videos/Plain (EU) [b].webm",
            "videos/Plain (EU) [b].mkv",
            "manuals/Plain (EU) [b].pdf",
            "covers/Plain (EU) [b].jpeg",
            "screenshots/Set/R & D/Alpha.jpg",
            "titlescreens/Set/R & D/Alpha.png",
            "covers/Set/R & D/Alpha.png",
            "manuals/Set/R & D/Alpha.pdf",
            "titlescreens/Title.webp",
            "covers/Title.png",
            "covers/Box.jpg",
            "miximages/Alpha.png",
        ],
        10,
    );
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn flattened_sort_and_media() {
    compare(
        "psx",
        &[
            "flatten.txt",
            "CD/Second.chd",
            "CD/One/First.CUE",
            "third.pbp",
        ],
        r#"<gameList>
  <game><path>./CD/One/First.CUE</path><name>ZZZ</name><favorite>true</favorite></game>
  <game><path>./CD/Second.chd</path><sortname>AAA</sortname><kidgame>1</kidgame></game>
</gameList>"#,
        &["covers/CD/One/First.webp", "videos/CD/Second.mp4"],
        3,
    );
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn discovery_without_gamelist() {
    compare(
        "snes",
        &[
            "a.SFC",
            "Demo.v2/First.smc",
            "Demo.v2/Second.7z",
            "Ignore.gb",
        ],
        "",
        &["covers/Demo.v2.webp"],
        4,
    );
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn retroflux_writes_are_readable_by_es_de() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("ROMs");
    let files = ["Set & Co/One.gb", "Unplayed.gb"];
    for file in files {
        write(&root.join("gb").join(file), "");
    }
    let catalog = Catalog::new(root, Default::default());
    let game = catalog.games(&["*"]).next().unwrap().unwrap();
    assert_eq!(game.name, "One");
    let when = std::time::SystemTime::now();
    catalog.set_favorite(&game, true).unwrap();
    catalog.record_play(&game, when).unwrap();
    catalog
        .finish_play(&game, when, std::time::Duration::from_secs(321))
        .unwrap();
    let document = fs::read_to_string(home.path().join("ES-DE/gamelists/gb/gamelist.xml")).unwrap();
    assert!(!document.contains("Unplayed"));
    compare("gb", &files, &document, &[], 3);
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn es_de_reads_updates_to_preexisting_late_path_records() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("ROMs");
    let files = ["Set/A & B.gb", "Other.gb"];
    for file in files {
        write(&root.join("gb").join(file), "");
    }
    let path = home.path().join("ES-DE/gamelists/gb/gamelist.xml");
    write(
        &path,
        r#"<gameList>
      <game><favorite>true</favorite><playcount>009</playcount><playtime>40</playtime>
        <desc><![CDATA[Keep <this> & that]]></desc><path>./Set/A &amp; B.gb</path></game>
      <folder><name>Custom Set</name><lastplayed/><path>./Set</path></folder>
      <game><path>./Other.gb</path><favorite>true</favorite></game>
    </gameList>"#,
    );
    let catalog = Catalog::new(root, Default::default());
    let game = catalog.games(&["*"]).next().unwrap().unwrap();
    assert_eq!(game.name, "A & B");
    let now = std::time::SystemTime::now();
    catalog.set_favorite(&game, false).unwrap();
    catalog.record_play(&game, now).unwrap();
    let saved = catalog
        .finish_play(&game, now, std::time::Duration::from_secs(2))
        .unwrap();
    assert!(!saved.is_favorite());
    assert_eq!((saved.play_count(), saved.play_time().as_secs()), (10, 42));
    compare("gb", &files, &fs::read_to_string(path).unwrap(), &[], 3);
}

#[test]
#[ignore = "requires the pinned headless ES-DE executable"]
fn collection_eligibility() {
    compare(
        "gb",
        &["Aux.gb", "yes.GB", "normal.gbc", "unlisted.zip"],
        r#"<gameList>
  <game><path>./Aux.gb</path><favorite>true</favorite><nogamecount>true</nogamecount></game>
  <game>
    <path>./yes.GB</path><favorite>true</favorite><nogamecount>True</nogamecount>
    <desc><![CDATA[   ]]></desc><publisher>&#32;</publisher><developer>   </developer>
  </game>
  <game>
    <path>./normal.gbc</path><favorite>1</favorite><nogamecount>1</nogamecount>
    <desc>first &amp; second<![CDATA[ignored]]></desc>
    <developer>Studio<!-- split -->ignored</developer>
    <publisher><![CDATA[Team A & B]]>ignored</publisher>
    <genre>   <![CDATA[Action]]>   </genre>
  </game>
</gameList>"#,
        &[],
        4,
    );
}
