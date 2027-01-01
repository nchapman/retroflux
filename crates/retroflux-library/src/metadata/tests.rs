use super::*;

fn import(path: &Path, root: &Path) -> io::Result<Gamelist> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Gamelist::default()),
        Err(e) => return Err(e),
    };
    Gamelist::import(&meta, || fs::File::open(path).map(BufReader::new), root)
        .map(|(list, _, _)| list)
}

fn parse(xml: &str) -> Gamelist {
    Gamelist::parse(xml.as_bytes(), Path::new("/roms/test")).unwrap()
}

#[test]
fn indentation_does_not_exhaust_the_budget_for_ten_thousand_scraped_games() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gamelist.xml");
    let mut out = io::BufWriter::new(fs::File::create(&file).unwrap());
    writeln!(out, "<gameList>").unwrap();
    for i in 0..10_000 {
        writeln!(
            out,
            "  <game>
    <path>./{i}.gb</path>
    <name>Game {i}</name>
    <sortname>Title {i}</sortname>
    <desc>Example.</desc>
    <rating>0.7</rating>
    <releasedate>19900101T000000</releasedate>
    <developer>Team</developer>
    <publisher>Publisher</publisher>
    <genre>Platform</genre>
    <players>1</players>
    <favorite>true</favorite>
    <kidgame>true</kidgame>
    <completed>true</completed>
    <playcount>3</playcount>
    <playtime>7260</playtime>
    <lastplayed>20250401T143000</lastplayed>
  </game>"
        )
        .unwrap();
    }
    writeln!(out, "</gameList>").unwrap();
    out.flush().unwrap();
    let list = import(&file, dir.path()).unwrap();
    assert_eq!(list.games.len(), 10_000);
    let last = list.get(Path::new("9999.gb"), false).unwrap();
    assert_eq!(last.get("name"), Some("Game 9999"));
    assert_eq!(last.get("playtime"), Some("7260"));
}

#[test]
fn game_defaults_and_xml_text_follow_the_declarations() {
    let game = Metadata::default();
    for key in [
        "name",
        "sortname",
        "collectionsortname",
        "desc",
        "screen",
        "controller",
        "altemulator",
    ] {
        assert_eq!(game.get(key), Some(""));
    }
    for key in ["rating", "playcount", "playtime", "lastplayed"] {
        assert_eq!(game.get(key), Some("0"));
    }
    for key in ["developer", "publisher", "genre", "players"] {
        assert_eq!(game.get(key), Some("unknown"));
    }
    for key in [
        "favorite",
        "completed",
        "kidgame",
        "hidden",
        "broken",
        "nogamecount",
        "nomultiscrape",
        "hidemetadata",
    ] {
        assert_eq!(game.get(key), Some("false"));
        assert!(!game.flag(key));
    }
    assert_eq!(game.get("releasedate"), Some("19700101T000000"));
    assert_eq!(game.get("folderlink"), None);

    let list = parse(
        r#"<gameList><game><path>./game</path>
        <name>À &amp; B</name><name>ignored</name><sortname>B</sortname>
        <collectionsortname>C</collectionsortname>
        <desc><![CDATA[Line <one>
Line two]]></desc><rating>0.80</rating><releasedate>19920229T000000</releasedate>
        <players>1-4</players><developer/><developer>ignored</developer>
        <favorite>true</favorite><hidden>True</hidden><completed>1</completed>
        <kidgame> true </kidgame><genre>true</genre><broken>true</broken>
        <altemulator>Label</altemulator><command>ignored</command>
    </game></gameList>"#,
    );
    let game = list.get(Path::new("game"), false).unwrap();
    assert_eq!(game.get("name"), Some("À & B"));
    assert_eq!(game.get("sortname"), Some("B"));
    assert_eq!(game.get("collectionsortname"), Some("C"));
    assert_eq!(game.get("desc"), Some("Line <one>\nLine two"));
    assert_eq!(game.get("rating"), Some("0.80"));
    assert_eq!(game.get("releasedate"), Some("19920229T000000"));
    assert_eq!(game.get("players"), Some("1-4"));
    assert_eq!(game.get("developer"), Some("unknown"));
    assert!(game.flag("favorite") && game.flag("broken"));
    for key in ["hidden", "completed", "kidgame", "genre"] {
        assert!(!game.flag(key));
    }
    assert_eq!(game.get("altemulator"), Some("Label"));
    assert_eq!(game.get("command"), None);
    assert_eq!(game.get("path"), None);
}

#[test]
fn folder_and_file_keys_are_distinct_and_last_entry_wins() {
    let list = parse(
        r#"<gameList>
        <folder><path>./sub/</path><folderlink>item</folderlink><sortname>ignored</sortname>
        <favorite>true</favorite><hidden>true</hidden></folder>
        <game><path>sub</path><favorite>true</favorite></game>
        <game><path>./sub</path><rating/><name> </name></game>
        <game><path>.\sub\item</path><favorite>true</favorite></game>
    </gameList>"#,
    );
    let folder = list.get(Path::new("sub"), true).unwrap();
    assert_eq!(folder.get("folderlink"), Some("item"));
    for key in [
        "sortname",
        "collectionsortname",
        "playcount",
        "playtime",
        "altemulator",
        "screen",
        "nogamecount",
    ] {
        assert_eq!(folder.get(key), None);
    }
    assert!(folder.flag("hidden") && folder.flag("favorite"));
    assert_eq!(
        list.get(Path::new("sub"), false),
        Some(&Metadata::default())
    );
    assert_eq!(
        list.favorites().collect::<Vec<_>>(),
        [Path::new("sub/item")]
    );
}

#[test]
fn system_emulator_labels_in_either_location_do_not_override_games() {
    let emulator = "<alternativeEmulator><label>System</label></alternativeEmulator>";
    let game = "<game><path>./file</path></game>";
    for fragment in [
        format!("{emulator}<gameList>{game}</gameList>"),
        format!("<gameList>{game}</gameList>{emulator}"),
        format!("<gameList>{emulator}{game}</gameList>"),
    ] {
        let list = parse(&format!("\u{feff}<?xml version=\"1.0\"?>\n{fragment}"));
        assert_eq!(
            list.get(Path::new("file"), false),
            Some(&Metadata::default())
        );
    }
}

#[test]
fn xml_paths_are_confined_and_never_need_to_exist() {
    let mut xml = String::from("<gameList>");
    for path in [
        "",
        ".",
        "..",
        "../other",
        "./sub/../../other",
        "..\\other",
        "./C:/other",
        "C:\\other",
        "/roms/test-other/file",
        "/roms/test/../other",
        "/roms/test",
        "/roms/test/inside",
    ] {
        xml.push_str(&format!(
            "<game><path>{path}</path><favorite>true</favorite></game>"
        ));
    }
    xml.push_str("</gameList>");
    let list = parse(&xml);
    assert_eq!(list.favorites().collect::<Vec<_>>(), [Path::new("inside")]);
}

#[test]
fn split_reads_preserve_first_text_node_and_do_not_leak_between_records() {
    let input = r#"<gameList>
        <game><name>É &#x2605; &amp; B<!-- stop -->ignored</name>
          <desc><![CDATA[<b>&hi</b>]]>ignored</desc>
          <path>./A.gb</path><path>./B.gb</path><favorite>true</favorite></game>
        <game><path>./B.gb</path><name><x>nested</x>direct</name></game>
        <extension><game><path>./bogus</path></game></extension>
        <game><path/><path>./ignored</path></game>
    </gameList>"#;
    let reader = BufReader::with_capacity(3, input.as_bytes());
    let list = Gamelist::parse(reader, Path::new("/roms")).unwrap();
    assert_eq!(list.games.len(), 2);
    let a = &list.games[Path::new("A.gb")];
    assert_eq!(a.get("name"), Some("É ★ & B"));
    assert_eq!(a.get("desc"), Some("<b>&hi</b>"));
    assert!(a.flag("favorite"));
    let b = &list.games[Path::new("B.gb")];
    assert_eq!(b.get("name"), Some("direct"));
    assert!(!b.flag("favorite"));
    assert_eq!(b.get("desc"), Some(""));
}

#[test]
fn reject_oversized_tokens_fields_nesting_and_record_counts() {
    let block = "a".repeat(1024 * 1024);
    let half = &block[..block.len() / 2];
    for content in [
        format!("<!--{block}-->"),
        format!("<game><desc>{half}&amp;{half}</desc></game>"),
        format!("{}{}", "<x>".repeat(32), "</x>".repeat(32)),
        "<game/>".repeat(100_001),
    ] {
        let xml = format!("<gameList>{content}</gameList>");
        let result = Gamelist::parse(xml.as_bytes(), Path::new("/roms"));
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn load_distinguishes_absent_or_empty_from_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gamelist.xml");
    let load = || import(&path, dir.path());
    assert!(load().unwrap().games.is_empty());
    fs::write(&path, "").unwrap();
    assert!(load().unwrap().games.is_empty());
    fs::write(&path, "<gameList><game><path>./a</path></game></gameList>").unwrap();
    assert!(load().unwrap().get(Path::new("a"), false).is_some());
    for xml in [
        "<gameList>",
        "<gamelist/>",
        "<gameList/><gameList/>",
        "<gameList><game></folder></gameList>",
        "<gameList><game><path>./x</path></game><game>",
        "<gameList><game bad/></gameList>",
        "<gameList><game>&#1;</game></gameList>",
        "<gameList><game>&undeclared;</game></gameList>",
        "<gameList><game><1bad/></game></gameList>",
        "<gameList>invalid]]>text</gameList>",
        "garbage<gameList/>",
        "<!DOCTYPE gameList [<!ENTITY secret SYSTEM 'file:///missing'>]><gameList>&secret;</gameList>",
    ] {
        fs::write(&path, xml).unwrap();
        assert_eq!(
            load().err().map(|err| err.kind()),
            Some(io::ErrorKind::InvalidData),
            "{xml}"
        );
    }
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(load().err().unwrap().kind(), io::ErrorKind::InvalidData);
    fs::File::create(&path)
        .unwrap()
        .set_len(MAX_BYTES + 1)
        .unwrap();
    assert_eq!(load().err().unwrap().kind(), io::ErrorKind::InvalidData);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(load().err().unwrap().kind(), io::ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn load_rejects_symlinked_gamelists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gamelist.xml");
    fs::write(dir.path().join("other"), "<gameList/>").unwrap();
    std::os::unix::fs::symlink("other", &path).unwrap();
    assert_eq!(
        import(&path, dir.path()).err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
}
