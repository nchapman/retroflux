use super::*;
use rusqlite::StatementStatus;

const GB: &[&str] = &["gb"];

fn fixture(paths: &[&str]) -> io::Result<tempfile::TempDir> {
    let home = tempfile::tempdir()?;
    for directory in ["ROMs", "ES-DE/gamelists/gb", "private"] {
        fs::create_dir_all(home.path().join(directory))?;
    }
    for file in paths {
        let path = home.path().join("ROMs").join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, [])?;
    }
    Ok(home)
}
fn open(home: &Path) -> io::Result<Catalog> {
    Catalog::open_working(home.join("ROMs"), Default::default(), &home.join("private"))
}

#[test]
fn warm_view_uses_no_portable_files_and_matches_visible_order_and_details() -> Result<()> {
    let home = fixture(&[
        "GB/S/one.gb",
        "GB/S-/two.gb",
        "GB/S/secret.gb",
        "GB/Other/hidden.gb",
        "GB/D/noload.txt",
        "GB/D/off.gb",
        "GB/omit.gb",
        "GB/flatten.txt",
        "gba/three.gba",
        "psx/disc.cue",
        "psx/two.cue",
        "psx/set.m3u",
    ])?;
    let root = home.path().join("ROMs");
    fs::write(root.join("psx/set.m3u"), "disc.cue\ntwo.cue\n")?;
    let data = home.path().join("ES-DE/gamelists");
    fs::write(data.join("gb/gamelist.xml"),"<gameList>
        <game><path>./S/one.gb</path><name>Alpha</name><sortname>Straße</sortname><playcount>007</playcount><rating>0.750</rating><desc>Long text</desc></game>
        <game><path>./S-/two.gb</path><name>STRASSE</name><favorite>true</favorite></game>
        <game><path>./omit.gb</path><nogamecount>true</nogamecount></game>
        <game><path>./S/secret.gb</path><hidden>true</hidden></game>
        <folder><path>./Other</path><hidden>true</hidden></folder></gameList>")?;
    let filters = &["gb", "gba", "m3u", "cue"];
    let expected = Catalog::new(root.clone(), Default::default())
        .all_games_report(filters)?
        .games;
    assert_eq!(expected.len(), 4);
    let catalog = open(home.path())?;
    assert_eq!(catalog.index_all_games(filters)?, expected.len());
    drop(catalog);
    let catalog = open(home.path())?;
    // The working session is bound. Make every actual source unavailable
    // before opening the view, not just after filling the window.
    fs::rename(&data, home.path().join("moved-xml"))?;
    fs::rename(&root, home.path().join("moved-roms"))?;
    let mut view = catalog.all_games_view(&["gba", "cue", "m3u", "gb", "gb"], 1)?;
    for (i, game) in expected.iter().enumerate() {
        let card = view.show(i)?[0].clone();
        assert_eq!(&view.game(&card)?, game);
        assert_eq!(view.position(&card.system, &card.path)?, Some(i));
        assert_eq!(card.plays, game.play_count());
        assert_eq!(card.rating, game.metadata.rating());
        assert_eq!(card.favorite, game.is_favorite());
    }
    assert!(catalog.set_favorite(&expected[0], true).is_err());
    Ok(())
}

#[test]
fn equivalent_extension_filters_reuse_the_same_order() -> Result<()> {
    let home = fixture(&["gb/A.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(&["GB", "gb"])?;
    assert_eq!(catalog.all_games_view(GB, 1)?.show(0)?[0].title, "A");
    assert_eq!(catalog.index_game_system("gb", &["Gb"])?, 0);
    Ok(())
}

#[test]
fn accepting_an_unindexed_system_fences_the_old_view() -> Result<()> {
    let home = fixture(&["gb/A.gb"])?;
    let catalog = open(home.path())?;
    let filters = &["gb", "gba"];
    catalog.index_all_games(filters)?;
    let mut old = catalog.all_games_view(filters, 1)?;
    assert_eq!(old.show(0)?[0].title, "A");
    fs::create_dir(home.path().join("ROMs/gba"))?;
    fs::write(home.path().join("ROMs/gba/B.gba"), [])?;
    assert_eq!(
        catalog
            .metadata_games(filters, Some("gba"))
            .next()
            .unwrap()?
            .name,
        "B"
    );
    catalog.checkpoint()?;
    assert_eq!(old.show(0).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(catalog.all_games_view(filters, 1).is_err());
    assert_eq!(catalog.index_game_system("gba", filters)?, 1);
    assert_eq!(catalog.all_games_view(filters, 1)?.len(), 2);
    Ok(())
}

#[test]
fn empty_filter_changes_and_removal_publish_complete_revisions() -> Result<()> {
    let home = fixture(&["gb/A.gb", "gba/B.gba"])?;
    let catalog = open(home.path())?;
    assert!(catalog.all_games_view(GB, 0).is_err());
    assert!(catalog.index_game_system("gb", GB).is_err());
    assert_eq!(catalog.index_all_games(&[])?, 0);
    let mut empty = catalog.all_games_view(&[], 2)?;
    assert!(empty.is_empty());
    assert!(empty.show(usize::MAX)?.is_empty());
    assert!(catalog.all_games_view(GB, 2).is_err());
    assert_eq!(catalog.index_all_games(GB)?, 1);
    assert_eq!(empty.show(0).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    let mut view = catalog.all_games_view(GB, 2)?;
    assert_eq!(view.show(0)?[0].title, "A");
    fs::remove_dir_all(home.path().join("ROMs/gb"))?;
    assert_eq!(catalog.index_game_system("gb", GB)?, 1);
    assert_eq!(view.show(0).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(catalog.all_games_view(GB, 2)?.is_empty());
    Ok(())
}

#[test]
fn activity_never_rewrites_order_and_fill_moves_only_the_selected_key() -> Result<()> {
    let home = fixture(&["gb/A.gb", "gb/Z.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let store = catalog.browse_store()?;
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER no_order_delete BEFORE DELETE ON browse_order
        BEGIN SELECT RAISE(ABORT,'order touched'); END;
        CREATE TEMP TRIGGER no_block_insert BEFORE INSERT ON browse_blocks
        BEGIN SELECT RAISE(ABORT,'ranks touched'); END;",
    )?;
    let mut view = catalog.all_games_view(GB, 1)?;
    let first = view.show(0)?[0].clone();
    let game = view.game(&first)?;
    catalog.set_favorite(&game, true)?;
    assert_eq!(view.show(0).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    catalog.flush_working()?;
    assert_eq!(catalog.index_game_system("gb", GB)?, 0);
    let mut view = catalog.all_games_view(GB, 1)?;
    assert!(view.show(0)?[0].favorite);
    let last = view.show(1)?[0].clone();
    let game = view.game(&last)?;
    store.db()?.execute_batch(
        "DROP TRIGGER no_block_insert; DROP TRIGGER no_order_delete;
        CREATE TEMP TRIGGER protect_first BEFORE DELETE ON browse_order
        WHEN old.entry_id=(SELECT entry_id FROM entries WHERE path='A.gb')
        BEGIN SELECT RAISE(ABORT,'unrelated key changed'); END;",
    )?;
    let data = Enrichment {
        name: "!New".into(),
        description: Some("Description".into()),
        ..Default::default()
    };
    assert!(catalog.enrich(&game, &data)?.is_some());
    assert_eq!(
        view.position("gb", &last.path).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    let mut fresh = catalog.all_games_view(GB, 1)?;
    assert_eq!(fresh.position("gb", &last.path)?, Some(0));
    assert_eq!(fresh.show(0)?[0].title, "!New");
    assert_eq!(fresh.position("gb", &first.path)?, Some(1));
    catalog.flush_working()?;
    assert_eq!(catalog.index_all_games(GB)?, 0);
    Ok(())
}

#[test]
fn failed_publication_rolls_back_keys_and_fences_views_until_recovery() -> Result<()> {
    let home = fixture(&["gb/A.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let mut view = catalog.all_games_view(GB, 1)?;
    let card = view.show(0)?[0].clone();
    let store = catalog.browse_store()?;
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER stop BEFORE INSERT ON browse_blocks
        BEGIN SELECT RAISE(ABORT,'disk full'); END",
    )?;
    fs::write(home.path().join("ROMs/gb/B.gb"), [])?;
    assert!(catalog.index_game_system("gb", GB).is_err());
    assert_eq!(
        view.game(&card).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        store
            .db()?
            .query_row("SELECT count(*) FROM browse_order", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    drop(view);
    drop(catalog);
    let catalog = open(home.path())?;
    assert!(catalog.all_games_view(GB, 1).is_err());
    assert_eq!(catalog.index_all_games(GB)?, 1);
    let mut view = catalog.all_games_view(GB, 1)?;
    fs::write(home.path().join("ES-DE/gamelists/gb/gamelist.xml"), "<bad>")?;
    catalog.invalidate();
    assert!(view.show(0).is_err());
    assert!(catalog.index_all_games(GB).is_err());
    assert!(catalog.all_games_view(GB, 1).is_err());
    Ok(())
}

#[test]
fn bounded_deep_seeks_and_overlap_reuse_while_writer_is_busy() -> Result<()> {
    let home = fixture(&[])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let store = catalog.browse_store()?;
    let db = store.db()?;
    db.execute_batch("INSERT INTO systems(system) VALUES('gb');
        WITH RECURSIVE seq(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM seq WHERE i<9999)
        INSERT INTO entries(entry_id,system,path,kind,present) SELECT i+1,'gb',i||'.gb','game',1 FROM seq;
        INSERT INTO browse_order SELECT CAST(printf('%05d',entry_id) AS BLOB),entry_id FROM entries;")?;
    blocks::maintain(&db, &[vec![]])?;
    drop(db);
    let mut view = catalog.all_games_view(GB, 16)?;
    assert_eq!(view.show(0)?.len(), 16);
    let steps = |view: &AllGamesView| {
        view.db
            .prepare_cached(RANGE)
            .unwrap()
            .reset_status(StatementStatus::VmStep)
    };
    let initial = steps(&view);
    assert!(initial > 0);
    assert_eq!(view.show(1)?[0].title, "1");
    assert_eq!(steps(&view), 0);
    // Keep the writer mutex and an uncommitted revision for the whole jump.
    let mut db = store.db()?;
    let tx = db.transaction()?;
    tx.execute("UPDATE browse_state SET revision=revision+1", [])?;
    let tail = view.show(9984)?.last().unwrap().clone();
    assert_eq!(tail.title, "9999");
    assert!(steps(&view) < initial * 3, "deep seek walked the prefix");
    assert_eq!(view.position("gb", &tail.path)?, Some(9999));
    assert_eq!(view.show(9999)?.len(), 1);
    assert!(view.show(usize::MAX)?.is_empty());
    tx.rollback()?;
    drop(db);
    let mut view = catalog.all_games_view(GB, 16)?;
    for first in (0..=256).chain((0..256).rev()) {
        let screen = view.show(first)?;
        assert_eq!(screen.first().unwrap().title, first.to_string());
        assert_eq!(screen.last().unwrap().title, (first + 15).to_string());
        assert!(view.cards.len() <= 48);
    }
    assert!(view.decoded <= 512 + 48);
    Ok(())
}
