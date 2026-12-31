use super::*;

fn v1(db: &Connection, roots: &[Vec<u8>; 3]) -> Result<()> {
    db.execute_batch(include_str!("v1.sql"))?;
    db.execute_batch(
        "CREATE TABLE binding(roms BLOB, data BLOB, state BLOB) STRICT;
         PRAGMA user_version=1;
         INSERT INTO systems(system,xml_state,xml_hash,generation,revision,published_through)
         VALUES('gb','present',zeroblob(32),12,5,3);
         INSERT INTO entries(system,path,kind,present,in_xml,name,playcount,favorite,folderlink)
         VALUES ('gb','A.gb','game',1,1,'Title','007','true',NULL),
                ('gb','A.gb','folder',0,1,'Stale',NULL,NULL,'./B.gb'),
                ('gb','B.gb','game',NULL,0,'Downloaded','oops',NULL,NULL),
                ('gb','C.gb','game',1,0,NULL,NULL,NULL,NULL);
         INSERT INTO edits VALUES ('gb',4,'A.gb','game','favorite','set','false','true'),
                                  ('gb',5,'B.gb','game','name','fill','','Downloaded');
         INSERT INTO pending_art VALUES ('gb','A.gb','game',3,zeroblob(32),'/gb/A.webp'),
                                        ('gb','B.gb','game',5,zeroblob(32),'/gb/B.webp');",
    )?;
    db.execute(
        "INSERT INTO binding VALUES(?,?,?)",
        params![roots[0], roots[1], roots[2]],
    )?;
    Ok(())
}

fn identities() -> [Vec<u8>; 3] {
    [vec![1], vec![2], vec![3]]
}

#[test]
fn keeps_membership_working_values_and_both_receipt_lifetimes() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    v1(&db, &identities())?;
    open(&mut db, false, &identities())?;
    open(&mut db, false, &identities())?;
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        3
    );
    assert!(
        db.prepare(
            "SELECT 1 FROM systems WHERE system='gb' AND generation=12 AND revision=5
         AND published_through=3 AND flatten=0",
        )?
        .exists([])?
    );
    let list = projection::load(&db, "gb")?;
    let game = list.get(Path::new("A.gb"), false).unwrap();
    assert_eq!(game.get("playcount"), Some("007"));
    assert_eq!(game.get("favorite"), Some("true"));
    assert_eq!(
        list.get(Path::new("A.gb"), true).unwrap().get("folderlink"),
        Some("./B.gb")
    );
    assert_eq!(
        list.get(Path::new("B.gb"), false).unwrap().get("playcount"),
        Some("oops")
    );
    assert!(list.get(Path::new("C.gb"), false).is_none());
    let missing = "VALUES ('A.gb','folder',0,1,NULL,NULL),
                          ('A.gb','game',1,1,3,'/gb/A.webp'),
                          ('B.gb','game',NULL,0,5,'/gb/B.webp'),
                          ('C.gb','game',1,0,NULL,NULL)
                   EXCEPT SELECT path,kind,present,in_xml,fill_revision,remote
                   FROM entries LEFT JOIN pending_art USING(entry_id)";
    assert!(!db.prepare(missing)?.exists([])?);
    let patches = journal::reduce(&db, "gb", 5)?;
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].fields, [("favorite", "true".into())]);
    assert_eq!(patches[1].fields, [("name", "Downloaded".into())]);
    Ok(())
}

#[test]
fn rejects_invalid_state_without_losing_v1() -> Result<()> {
    for bad in [
        "DELETE FROM binding",
        "INSERT INTO binding SELECT * FROM binding",
        "UPDATE binding SET data=NULL",
        "UPDATE binding SET state=x'00'",
        "UPDATE systems SET prepared_through=4,prepared_hash=zeroblob(32)",
        "UPDATE edits SET before_value=NULL",
        "UPDATE edits SET revision=6 WHERE revision=4",
        "UPDATE pending_art SET fill_revision=6",
        "UPDATE pending_art SET fill_revision=4",
        "PRAGMA foreign_keys=OFF; UPDATE edits SET path='gone'; PRAGMA foreign_keys=ON",
        // Fails during journal validation, after dropping the old tables.
        "UPDATE edits SET before_value='invalid' WHERE field='favorite'",
    ] {
        let mut db = Connection::open_in_memory()?;
        v1(&db, &identities())?;
        db.execute_batch(bad)?;
        let error = open(&mut db, false, &identities()).expect_err(bad);
        if bad.contains("prepared") {
            assert!(error.to_string().contains("v1 writer"));
        }
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(
            db.prepare("SELECT 1 FROM entries WHERE playcount='007'")?
                .exists([])?
        );
        assert_eq!(
            db.query_row("SELECT count(path) FROM edits", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert_eq!(
            db.query_row("SELECT count(path) FROM pending_art", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
    }
    Ok(())
}

#[test]
fn v2_gains_an_unpublished_index_without_changing_local_ids() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(SCHEMA)?;
    db.execute_batch(
        "PRAGMA user_version=2;
        INSERT INTO binding VALUES(1,x'01',x'02',x'03');
        INSERT INTO systems(system) VALUES('gb');
        INSERT INTO entries(entry_id,system,path,kind) VALUES(42,'gb','A.gb','game');
        INSERT INTO activity(entry_id,favorite) VALUES(42,1);",
    )?;
    open(&mut db, false, &identities())?;
    assert!(
        db.prepare(
            "SELECT 1 FROM browse_state, activity WHERE policy IS NULL
        AND entry_id=42 AND favorite=1"
        )?
        .exists([])?
    );
    Ok(())
}

#[test]
fn only_a_fresh_database_gets_a_new_binding() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    assert!(open(&mut db, false, &identities()).is_err());
    open(&mut db, true, &identities())?;
    open(&mut db, false, &identities())?;
    let mut other = identities();
    other[0].push(4);
    assert!(open(&mut db, false, &other).is_err());
    db.execute_batch("PRAGMA user_version=99")?;
    assert!(open(&mut db, false, &identities()).is_err());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        99
    );
    db.execute_batch("PRAGMA user_version=2; DELETE FROM binding")?;
    assert!(open(&mut db, false, &identities()).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn migrates_then_flushes_against_the_accepted_xml() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().canonicalize()?;
    let roms = home.join("roms");
    let data = home.join("ES-DE");
    let state = home.join("private");
    fs::create_dir_all(roms.join("gb"))?;
    fs::write(roms.join("gb/A.gb"), [])?;
    fs::create_dir_all(data.join("gamelists/gb"))?;
    fs::create_dir(&state)?;
    let file = data.join("gamelists/gb/gamelist.xml");
    let xml = "<gameList><!--keep--><game><path>./A.gb</path><name>Title</name>\
               <playcount>007</playcount><extension>saved</extension></game></gameList>";
    fs::write(&file, xml)?;
    {
        let db = Connection::open(state.join("catalog.sqlite"))?;
        v1(
            &db,
            &[identity(&roms)?, identity(&data)?, identity(&state)?],
        )?;
        db.execute_batch(
            "DELETE FROM pending_art; DELETE FROM edits WHERE revision=5;
                          DELETE FROM entries WHERE path!='A.gb' OR kind='folder'",
        )?;
        db.execute(
            "UPDATE systems SET revision=4,xml_hash=?",
            [blake3::hash(xml.as_bytes()).as_bytes()],
        )?;
    }
    let working = Catalog::open_working(roms.clone(), Default::default(), &state)?;
    assert!(working.publication_pending()?);
    let before = working.games(&["gb"]).next().unwrap()?;
    assert!(before.is_favorite());
    working.flush_working()?;
    drop(working);
    let saved = fs::read_to_string(file)?;
    assert!(saved.contains("<!--keep-->"));
    assert!(saved.contains("<extension>saved</extension>"));
    let direct = Catalog::new(roms, Default::default());
    let after = direct.games(&["gb"]).next().unwrap()?;
    assert_eq!(after.metadata, before.metadata);
    Ok(())
}
