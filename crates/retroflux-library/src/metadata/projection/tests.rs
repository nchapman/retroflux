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
        let mut count = 0;
        for &(name, _, _) in FIELDS {
            let expected = original.get(name);
            assert_eq!(field_name(name, folder).ok(), expected.map(|_| name));
            count += usize::from(expected.is_some());
        }
        assert_eq!(count, if folder { 18 } else { 24 });
    }
}

#[test]
fn browse_columns_receive_the_right_portable_values() {
    // An encoder and decoder sharing a swapped mapping can still round-trip.
    // Check each independently observable column against a single-field edit.
    let db = database();
    for (field, column) in [
        ("name", "title"),
        ("sortname", "sort_title"),
        ("collectionsortname", "collection_sort_title"),
        ("desc", "description"),
        ("releasedate", "release_date"),
        ("developer", "developer"),
        ("publisher", "publisher"),
        ("genre", "genre"),
        ("players", "players"),
        ("controller", "controller"),
        ("altemulator", "emulator"),
        ("screen", "screen"),
        ("folderlink", "folder_link"),
        ("lastplayed", "last_played"),
    ] {
        let folder = field == "folderlink";
        let entry = with_fields(&Metadata::empty(folder), &[(field, field.into())]).unwrap();
        put(&db, "gb", "a", folder, &entry).unwrap();
        let value: String = db
            .query_row(
                &format!(
                    "SELECT {column} FROM entries LEFT JOIN metadata USING(entry_id)
             LEFT JOIN activity USING(entry_id) WHERE kind=?"
                ),
                [kind(folder)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, field);
    }
    for (field, column) in [
        ("favorite", "favorite"),
        ("completed", "completed"),
        ("kidgame", "kid_game"),
        ("hidden", "hidden"),
        ("broken", "broken"),
        ("nogamecount", "exclude_from_counts"),
        ("nomultiscrape", "skip_scrape"),
        ("hidemetadata", "hide_metadata"),
    ] {
        let game = with_fields(&Metadata::default(), &[(field, "true".into())]).unwrap();
        put(&db, "gb", "a", false, &game).unwrap();
        assert!(
            db.query_row(
                &format!(
                    "SELECT {column} IS 1 FROM entries LEFT JOIN metadata USING(entry_id)
             LEFT JOIN activity USING(entry_id) WHERE kind='game'"
                ),
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap(),
            "{field}"
        );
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
        "INSERT INTO edits(system,revision,entry_id,field,operation,before_value,value)
         SELECT system,1,entry_id,'playcount','add','0','7' FROM entries
         WHERE system='gb' AND path='new' AND kind='game'",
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
            "SELECT present,in_xml,favorite IS NULL FROM entries LEFT JOIN activity USING(entry_id)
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

fn spellings(db: &Connection) -> Vec<(String, String)> {
    db.prepare("SELECT field,literal FROM spellings ORDER BY field")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn typed_values_keep_only_noncanonical_spellings() {
    let db = database();
    let (list, _, _) = read("<gameList><game><path>a</path>
        <rating>0.8</rating><favorite>true</favorite><hidden>TRUE</hidden>
        <completed>true</completed><playcount>007</playcount><playtime>18446744073709551615</playtime>
        <lastplayed>unparsed</lastplayed></game></gameList>");
    replace(&db, "gb", &list).unwrap();
    db.query_row(
        "SELECT rating,favorite,hidden,completed,plays,seconds,last_played
                  FROM metadata JOIN activity USING(entry_id)",
        [],
        |row| {
            assert_eq!(row.get::<_, f64>(0)?, f64::from(0.8_f32));
            assert!(row.get::<_, bool>(1)?);
            assert!(!row.get::<_, bool>(2)?);
            assert!(row.get::<_, bool>(3)?);
            assert_eq!(row.get::<_, [u8; 8]>(4)?, 7_u64.to_be_bytes());
            assert_eq!(row.get::<_, [u8; 8]>(5)?, u64::MAX.to_be_bytes());
            assert_eq!(row.get_ref(6)?.as_str()?, "unparsed");
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        spellings(&db),
        [
            ("hidden".into(), "TRUE".into()),
            ("playcount".into(), "007".into())
        ]
    );
    assert_eq!(load(&db, "gb").unwrap().games, list.games);
    for (literal, rating) in [
        ("1.1", 1.),
        ("NaN", 0.),
        ("inf", 0.),
        ("-0", 0.),
        ("0.800", f64::from(0.8_f32)),
    ] {
        let game = with_fields(&Metadata::default(), &[("rating", literal.into())]).unwrap();
        put(&db, "gb", "a", false, &game).unwrap();
        assert_eq!(
            db.query_row("SELECT rating FROM metadata", [], |r| r.get::<_, f64>(0))
                .unwrap(),
            rating
        );
        assert_eq!(spellings(&db), [("rating".into(), literal.into())]);
        assert_eq!(get(&db, "gb", "a", false).unwrap(), game);
    }
}

#[test]
fn activity_only_writes_preserve_metadata_and_clear_stale_spellings() {
    let db = database();
    let (list, _, _) = read(
        "<gameList><game><path>a</path><desc>keep</desc><rating>0.50</rating>
        <playcount>007</playcount><favorite>yes</favorite></game></gameList>",
    );
    replace(&db, "gb", &list).unwrap();
    for operation in ["INSERT", "UPDATE", "DELETE"] {
        db.execute_batch(&format!(
            "CREATE TRIGGER no_{operation} BEFORE {operation} ON metadata
            BEGIN SELECT RAISE(ABORT,'rewrote metadata'); END;"
        ))
        .unwrap();
    }
    let changed = with_fields(
        &list.games[Path::new("a")],
        &[("playcount", "8".into()), ("favorite", "true".into())],
    )
    .unwrap();
    put_activity(&db, "gb", "a", false, &changed).unwrap();
    assert_eq!(get(&db, "gb", "a", false).unwrap(), changed);
    assert_eq!(spellings(&db), [("rating".into(), "0.50".into())]);
    let bad = with_fields(
        &Metadata::default(),
        &[
            ("playcount", "oops".into()),
            ("playtime", "18446744073709551616".into()),
        ],
    )
    .unwrap();
    put_activity(&db, "gb", "b", false, &bad).unwrap();
    assert_eq!(get(&db, "gb", "b", false).unwrap(), bad);
    assert_eq!(load(&db, "gb").unwrap().games[Path::new("b")], bad);
    put_activity(&db, "gb", "b", false, &Metadata::default()).unwrap();
    assert_eq!(load(&db, "gb").unwrap().games.len(), 1);
    assert!(put_activity(&db, "gb", "b", true, &bad).is_err());
}
