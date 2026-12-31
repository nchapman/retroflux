use super::*;

#[test]
fn sqlite_sweep_commits_only_to_the_disposable_catalog_and_artwork_tree() {
    for journal in ["wal", "delete"] {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("roms");
        files(&root, &["gb/A.gb", "gb/B.gb"]);
        gamelist(
            home.path(),
            "<game><path>B.gb</path><name>B</name><desc>Mine</desc></game>",
        );
        let xml = home.path().join("ES-DE/gamelists/gb/gamelist.xml");
        let before = fs::read(&xml).unwrap();
        let mut catalog = Catalog::new(root, Default::default());
        catalog.import_sqlite_sweep(&home, journal).unwrap();
        let games = catalog
            .games(&["gb"])
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        let [a, b] = games.as_slice() else { panic!() };
        let state = home.path();
        assert_eq!(
            catalog.metadata_needs(&games, state).unwrap(),
            [Identify, Present]
        );
        let saved = catalog
            .publish_metadata(&[update(a), update(b)], state)
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(need(&catalog, a, state), Artwork(REMOTE.into()));
        catalog.set_favorite(a, true).unwrap();
        catalog.record_play(a, SystemTime::now()).unwrap();
        assert!(
            !catalog
                .publish_artwork(a, "/wrong.webp", &[1], state)
                .unwrap()
        );
        assert!(catalog.publish_artwork(a, REMOTE, &[1], state).unwrap());

        assert_eq!(need(&catalog, a, state), Present);
        assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (1, 1, 2, 1));
        catalog.finish_sqlite_sweep(journal).unwrap();
        let loaded = catalog
            .games(&["gb"])
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        let updated = loaded.iter().find(|g| g.path == a.path).unwrap();
        assert!(updated.is_favorite());
        assert_eq!(updated.play_count(), 1);
        assert_eq!(updated.metadata.description(), Some("A <test>"));
        assert!(loaded.contains(b));
        assert_eq!(catalog.sqlite_sweep_matches("New*").unwrap(), 1);
        assert_eq!(catalog.sqlite_sweep_matches("*absent*").unwrap(), 0);
        assert_eq!(fs::read(xml).unwrap(), before);
    }
}

#[test]
fn sqlite_sweep_rejects_inline_artwork_before_committing_a_batch() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    files(&root, &["gb/A.gb", "gb/B.gb"]);
    let mut catalog = Catalog::new(root, Default::default());
    catalog.import_sqlite_sweep(&home, "wal").unwrap();
    let games = catalog
        .games(&["gb"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let mut updates: Vec<_> = games.iter().map(update).collect();
    updates[1].1.artwork = Some(vec![1]);
    assert_eq!(
        catalog
            .publish_metadata(&updates, home.path())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        catalog.metadata_needs(&games, home.path()).unwrap(),
        [Identify, Identify]
    );
}

#[test]
fn sqlite_sweep_never_reuses_a_database() {
    let home = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::new(home.path().join("roms"), Default::default());
    let file = home.path().join("sweep.db");
    fs::write(&file, b"existing").unwrap();
    assert!(catalog.import_sqlite_sweep(&home, "wal").is_err());
    assert_eq!(fs::read(&file).unwrap(), b"existing");
}

#[test]
fn image_only_backlog_flushes_at_capacity_and_drains_the_tail_once() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    for i in 0..65 {
        files(&root, &[&format!("gb/{i:03}.gb")]);
    }
    let mut catalog = Catalog::new(root, Default::default());
    catalog.import_sqlite_sweep(&home, "delete").unwrap();
    let games = catalog
        .games(&["gb"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let state = home.path();
    for batch in games.chunks(16) {
        let updates: Vec<_> = batch.iter().map(update).collect();
        catalog.publish_metadata(&updates, state).unwrap();
    }
    for game in &games {
        assert!(catalog.publish_artwork(game, REMOTE, &[1], state).unwrap());
    }
    assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (5, 2, 0, 65));
    assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (5, 2, 0, 65));
    catalog.finish_sqlite_sweep("delete").unwrap();
}

#[test]
fn artwork_cleanup_joins_the_next_text_transaction_and_survives_rollback() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    files(&root, &["gb/A.gb", "gb/B.gb", "gb/C.gb"]);
    let mut catalog = Catalog::new(root, Default::default());
    catalog.import_sqlite_sweep(&home, "wal").unwrap();
    let games = catalog
        .games(&["gb"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let [a, b, c] = games.as_slice() else {
        panic!()
    };
    let state = home.path();
    catalog
        .publish_metadata(&[update(a), update(b)], state)
        .unwrap();
    for game in [a, b] {
        assert!(catalog.publish_artwork(game, REMOTE, &[1], state).unwrap());
        assert_eq!(need(&catalog, game, state), Present);
    }

    // A second connection sees only the committed rows, not queued cleanup.
    let db = rusqlite::Connection::open(state.join("sweep.db")).unwrap();
    let pending = || {
        db.query_row(
            "SELECT count(*) FROM games WHERE pending IS NOT NULL",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(pending(), 2);
    db.execute_batch(
        "CREATE TRIGGER stop BEFORE UPDATE OF title ON games
                      BEGIN SELECT RAISE(ABORT, 'injected text failure'); END;",
    )
    .unwrap();
    assert!(catalog.publish_metadata(&[update(c)], state).is_err());
    assert_eq!(pending(), 2);
    assert_eq!(need(&catalog, c, state), Identify);
    assert_eq!(need(&catalog, a, state), Present);

    db.execute_batch("DROP TRIGGER stop").unwrap();
    catalog.publish_metadata(&[update(c)], state).unwrap();
    assert_eq!(pending(), 1);
    assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (2, 0, 0, 2));
    assert!(catalog.publish_artwork(c, REMOTE, &[1], state).unwrap());
    assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (2, 1, 0, 3));
    assert_eq!(pending(), 0);
    assert_eq!(catalog.flush_sqlite_sweep().unwrap(), (2, 1, 0, 3));
}
