use super::*;

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO systems(system) VALUES ('gb'),('nes')")
        .unwrap();
    db
}

fn read(xml: &str) -> (Gamelist, Option<String>, Option<String>) {
    parse(xml.as_bytes(), Path::new("/roms/gb")).unwrap()
}

#[test]
fn settings_follow_the_first_direct_child_and_prefer_the_sibling_in_either_order() {
    let list = "<gameList>
        <extension><label>wrong</label><launchOnOtherScreen>true</launchOnOtherScreen></extension>
        <alternativeEmulator><label>child</label><label>ignored</label></alternativeEmulator>
        <launchOnOtherScreen>Fa&#108;se<!-- boundary -->ignored</launchOnOtherScreen>
        <launchOnOtherScreen>true</launchOnOtherScreen>
        <game><path>./a</path><altemulator>game</altemulator><screen>other</screen></game>
    </gameList>";
    let sibling =
        "<alternativeEmulator><label>A &amp; B<extra/>ignored</label></alternativeEmulator>";
    assert_eq!(read(list).1.as_deref(), Some("child"));
    for xml in [format!("{sibling}{list}"), format!("{list}{sibling}")] {
        let (parsed, label, screen) = read(&xml);
        assert_eq!(label.as_deref(), Some("A & B"));
        assert_eq!(screen.as_deref(), Some("False"));
        assert_eq!(
            parsed.games[Path::new("a")].get("altemulator"),
            Some("game")
        );
    }
    assert_eq!(
        read(&format!("{list}<alternativeEmulator/>{sibling}")).1,
        None
    );
    let (_, label, screen) = read(
        "<alternativeEmulator>
            <label/><label>ignored</label>
            <launchOnOtherScreen>false</launchOnOtherScreen>
        </alternativeEmulator><gameList/>",
    );
    assert_eq!(label.as_deref(), Some(""));
    assert_eq!(screen, None);
    assert!(
        parse(
            format!("{list}<alternativeEmulator><label>&bad;</label></alternativeEmulator>")
                .as_bytes(),
            Path::new(".")
        )
        .is_err()
    );
}

#[test]
fn all_scoped_fields_round_trip_by_name_without_normalizing_text() {
    let db = database();
    let mut xml = String::from("<gameList>");
    for kind in ["game", "folder"] {
        xml.push_str(&format!("<{kind}><path>./sub/a</path>"));
        for (name, _, _) in FIELDS {
            xml.push_str(&format!("<{name}>{kind}:{name}</{name}>"));
        }
        xml.push_str(&format!("</{kind}>"));
    }
    xml.push_str("</gameList>");
    let (list, _, _) = read(&xml);
    replace(&db, "gb", &list).unwrap();
    let loaded = load(&db, "gb").unwrap();
    for folder in [false, true] {
        let original = list.get(Path::new("sub/a"), folder).unwrap();
        assert_eq!(loaded.get(Path::new("sub/a"), folder), Some(original));
        assert_eq!(&get(&db, "gb", "sub/a", folder).unwrap(), original);
        let mut row = db.prepare("SELECT * FROM entries WHERE kind=?").unwrap();
        let mut rows = row.query([kind(folder)]).unwrap();
        let row = rows.next().unwrap().unwrap();
        let mut count = 0;
        for &(name, _, _) in FIELDS {
            let expected = original.get(name);
            assert_eq!(
                row.get_ref(name).unwrap().as_str_or_null().unwrap(),
                expected
            );
            assert_eq!(field_name(name, folder).ok(), expected.map(|_| name));
            count += usize::from(expected.is_some());
        }
        assert_eq!(count, if folder { 18 } else { 24 });
    }
}

#[test]
fn refresh_clears_overrides_but_keeps_inventory_other_systems_and_pending_keys() {
    let db = database();
    db.execute_batch(
        "INSERT INTO entries(system,path,kind,present) VALUES
         ('gb','a','game',1),('gb','b','game',1),('gb','c','game',0)",
    )
    .unwrap();
    let (list, _, _) = read(
        "<gameList>
            <game><path>a</path><favorite>true</favorite><playcount>007</playcount></game>
            <folder><path>b</path><name>old</name></folder>
        </gameList>",
    );
    for system in ["gb", "nes"] {
        replace(&db, system, &list).unwrap();
    }
    let changed = with_fields(
        &list.games[Path::new("a")],
        &[("favorite", "false".into()), ("rating", "0.80".into())],
    )
    .unwrap();
    for path in ["a", "b", "new"] {
        put(&db, "gb", path, false, &changed).unwrap();
    }
    db.execute_batch(
        "INSERT INTO edits(system,revision,path,kind,field,operation,value)
         VALUES('gb',1,'new','game','playcount','add','7')",
    )
    .unwrap();
    let working = load(&db, "gb").unwrap();
    assert_eq!(working.games.len(), 3);
    assert_eq!(
        working.games[Path::new("new")].get("playcount"),
        Some("007")
    );
    assert_eq!(working.games[Path::new("b")].get("rating"), Some("0.80"));
    let facts = |path| -> (Option<bool>, bool, bool) {
        db.query_row(
            "SELECT present,in_xml,favorite IS NULL FROM entries
             WHERE system='gb' AND path=? AND kind='game'",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(facts("a"), (Some(true), true, true));
    assert_eq!(facts("b"), (Some(true), false, true));
    assert_eq!(facts("new"), (None, false, true));
    let (fresh, _, _) =
        read("<gameList><game><path>c</path><developer>unknown</developer></game></gameList>");
    replace(&db, "gb", &fresh).unwrap();
    let refreshed = load(&db, "gb").unwrap();
    assert_eq!(refreshed.games, fresh.games);
    assert!(refreshed.folders.is_empty());
    assert_eq!(facts("a"), (Some(true), false, true));
    assert_eq!(facts("c"), (Some(false), true, true));
    assert_eq!(get(&db, "gb", "new", false).unwrap(), Metadata::default());
    assert_eq!(
        get(&db, "gb", "absent", true).unwrap(),
        Metadata::empty(true)
    );
    assert_eq!(load(&db, "nes").unwrap().games, list.games);
}

#[test]
fn reject_unknown_duplicate_and_wrong_kind_fields() {
    let base = Metadata::empty(true);
    assert!(field_name("path", true).is_err());
    assert!(with_fields(&base, &[("playcount", "3".into())]).is_err());
    assert!(with_fields(&base, &[("name", "A".into()), ("name", "B".into())]).is_err());
    assert!(put(&database(), "gb", "a", false, &base).is_err());
}
