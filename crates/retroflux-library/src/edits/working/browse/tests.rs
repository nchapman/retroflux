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
fn sparse_detail_reads_are_screen_bounded_and_revision_checked() -> Result<()> {
    let home = fixture(&["gb/A.gb", "gb/B.gb", "gb/C.gb", "gb/D.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let mut view = catalog.all_games_view(GB, 3)?;
    assert!(view.games_at(&[])?.is_empty());
    let games = view.games_at(&[1, 3])?;
    assert_eq!(games[0].name, "B");
    assert_eq!(games[1].name, "D");
    for indices in [&[0, 3], &[3, 2], &[3, 4]] {
        assert_eq!(
            view.games_at(indices).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    catalog.set_favorite(&games[1], true)?;
    assert_eq!(
        view.games_at(&[1, 3]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    // A later publication cannot bridge an unaccounted activity edit.
    catalog.flush_working()?;
    assert_eq!(
        view.refresh_descriptions().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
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

    let mut derived = catalog
        .all_games_view(GB, 16)?
        .query(GameScope::All, GameOrder::MostPlayed)?;
    assert_eq!(derived.window_stats(), (0, 0));
    assert_eq!(derived.show(9984)?.last(), Some(&tail));
    assert!(
        steps(&derived) < initial * 3,
        "derived seek walked the prefix"
    );
    assert_eq!(derived.position("gb", &tail.path)?, Some(9999));
    assert_eq!(derived.window_stats(), (1, 48));

    // Even after overlaying a title move, a deep fill must remain a seek.
    let mut view = catalog.all_games_view(GB, 16)?;
    let mut db = store.db()?;
    let tx = db.transaction()?;
    tx.execute("UPDATE browse_state SET revision=revision+1", [])?;
    tx.execute(
        "UPDATE browse_order SET sort_key=x'ff' WHERE entry_id=1",
        [],
    )?;
    store.commit_descriptions(tx, vec![(1, Some(b"00001".to_vec()))])?;
    drop(db);
    view.refresh_descriptions()?;
    assert_eq!(view.show(0)?[0].title, "0");
    let head = steps(&view);
    assert_eq!(view.show(9984)?.last(), Some(&tail));
    let end = steps(&view);
    assert!(
        head < initial * 5 && end < initial * 5,
        "overlay scan: {head}, {end} (base {initial})"
    );

    // A reader can keep pace with the shared log yet accumulate a large
    // contiguous cluster of moves. Reopen before it becomes a second index.
    for batch in 0..4_i64 {
        let mut db = store.db()?;
        let tx = db.transaction()?;
        tx.execute("UPDATE browse_state SET revision=revision+1", [])?;
        let first = batch * 1024 + 2;
        tx.execute(
            "UPDATE browse_order SET sort_key=CAST('z'||entry_id AS BLOB)
             WHERE entry_id>=? AND entry_id<?",
            params![first, first + 1024],
        )?;
        let changes = (first..first + 1024)
            .map(|id| (id, Some(format!("{id:05}").into_bytes())))
            .collect();
        store.commit_descriptions(tx, changes)?;
        drop(db);
        let result = view.refresh_descriptions();
        if batch == 3 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        } else {
            result?;
            assert_eq!(view.position("gb", &tail.path)?, Some(9999));
            assert_eq!(view.show(9984)?.last(), Some(&tail));
            assert!(steps(&view) < initial * 5);
        }
    }
    Ok(())
}

#[test]
fn derived_windows_match_collections_and_stable_arrangements() -> Result<()> {
    use GameOrder::*;
    use std::cmp::Reverse;
    let home = fixture(&[
        "GB/S/one.gb",
        "GB/S-/two.gb",
        "GB/Fuß.gb.zst",
        "GB/other.gb",
        "GB/omit.gb",
        "GB/bad.gb",
        "GB/blank.gb",
        "PSX/S/A.chd",
        "PSX/S/B.chd",
        "PSX/S/C.chd",
        "PSX/S/Set.m3u",
        "PSX/S/Other.m3u",
        "PSX/S-/D.chd",
        "PSX/Hidden.chd",
    ])?;
    fs::write(home.path().join("ES-DE/gamelists/gb/gamelist.xml"), "<gameList>
        <game><path>./S/one.gb</path><name>Straße</name><sortname>Zebra</sortname><playcount>007</playcount><playtime>18446744073709551615</playtime><lastplayed>202601</lastplayed><favorite>true</favorite><rating>0.7</rating></game>
        <game><path>./S-/two.gb</path><name>Alpha</name><playcount>7</playcount><playtime>9223372036854775808</playtime><lastplayed>202601</lastplayed><completed>true</completed><rating>0.70</rating></game>
        <game><path>./other.gb</path><playcount>18446744073709551615</playcount><favorite>true</favorite><rating>2</rating><completed>true</completed></game>
        <game><path>./omit.gb</path><playcount>2</playcount><favorite>true</favorite><nogamecount>true</nogamecount></game>
        <game><path>./bad.gb</path><sortname>Straße</sortname><playcount>invalid</playcount><playtime>000</playtime><lastplayed>2099</lastplayed><rating>NaN</rating></game>
        <game><path>./blank.gb</path><playcount>000</playcount><favorite>true</favorite></game>
    </gameList>")?;
    // Two non-counting playlists cover the same discs. Only explicit activity
    // should restore them, with the same Unicode and component tie breaks.
    let root = home.path().join("ROMs");
    for name in ["Set.m3u", "Other.m3u"] {
        fs::write(root.join("PSX/S").join(name), "A.chd\nB.chd\nC.chd\n")?;
    }
    let lists = home.path().join("ES-DE/gamelists/psx");
    fs::create_dir_all(&lists)?;
    fs::write(lists.join("gamelist.xml"), "<gameList>
        <game><path>./S/A.chd</path><sortname>Straße</sortname><favorite>true</favorite><playcount>007</playcount><lastplayed>202602</lastplayed></game>
        <game><path>./S/B.chd</path><name>Bonus</name><favorite>true</favorite><completed>true</completed></game>
        <game><path>./S/C.chd</path><favorite>true</favorite><playcount>8</playcount><lastplayed>2099</lastplayed><nogamecount>true</nogamecount></game>
        <game><path>./S/Set.m3u</path><nogamecount>true</nogamecount></game>
        <game><path>./S/Other.m3u</path><nogamecount>true</nogamecount></game>
        <game><path>./S-/D.chd</path><name>STRASSE</name><favorite>true</favorite><playcount>2</playcount><lastplayed>202602</lastplayed></game>
        <game><path>./Hidden.chd</path><hidden>true</hidden><favorite>true</favorite><playcount>1</playcount></game>
    </gameList>")?;
    let filters = &["gb", "chd", "m3u"];
    let reference = Catalog::new(root.clone(), ListingOptions::default());
    let all = reference.all_games_report(filters)?.games;
    assert_eq!(all.len(), 7);
    let mut candidates = all.clone();
    candidates.extend(reference.resolve(
        &["PSX/S/A.chd".into(), "PSX/S/B.chd".into()],
        filters,
        false,
    )?);
    let mut cases = Vec::new();
    for scope in [
        GameScope::All,
        GameScope::Favorites,
        GameScope::Recent(1),
        GameScope::Recent(2),
        GameScope::Recent(3),
        GameScope::Recent(usize::MAX),
        GameScope::Recent(0),
    ] {
        let base = match scope {
            GameScope::All => all.clone(),
            GameScope::Favorites => reference.favorites_report(filters)?.games,
            GameScope::Recent(limit) => reference.recent_report(filters, limit)?.games,
        };
        cases.push((scope, base));
    }
    drop(reference);
    let catalog = open(home.path())?;
    catalog.index_all_games(filters)?;
    fs::rename(&root, home.path().join("away"))?;
    fs::rename(
        home.path().join("ES-DE/gamelists"),
        home.path().join("away-xml"),
    )?;
    let mut view = catalog.all_games_view(filters, 1)?;
    let revision = view.revision();
    for (scope, base) in cases {
        for order in [
            Default,
            FavoritesFirst,
            RecentlyPlayed,
            MostPlayed,
            PlayTime,
            Rating,
            Completed,
            Unplayed,
            Search("strasse".into()),
            Search("fuss".into()),
            Search(String::new()),
        ] {
            let mut expected = base.clone();
            match &order {
                Default => (),
                FavoritesFirst => expected.sort_by_key(|g| !g.is_favorite()),
                RecentlyPlayed => expected.sort_by(|a, b| a.recent_key().cmp(&b.recent_key())),
                MostPlayed => expected.sort_by_key(|g| Reverse(g.play_count())),
                PlayTime => expected.sort_by_key(|g| Reverse(g.play_time())),
                Rating => expected.sort_by_key(|g| Reverse(g.metadata.rating().abs().to_bits())),
                Completed => expected.retain(|g| g.metadata.flag("completed")),
                Unplayed => expected.retain(|g| g.play_count() == 0),
                Search(s) => expected.retain(|g| g.name.to_uppercase().contains(&s.to_uppercase())),
            }
            view = view.query(scope.clone(), order.clone())?;
            assert_eq!(view.revision(), revision);
            assert_eq!(view.len(), expected.len(), "{scope:?} {order:?}");
            assert_eq!(
                view.favorites()?,
                expected.iter().filter(|g| g.is_favorite()).count()
            );
            assert!(view.show(expected.len())?.is_empty());
            for game in &candidates {
                if matches!(order, Search(_)) {
                    assert_eq!(
                        view.search_scope_contains(game.path.strip_prefix(&root)?)?,
                        base.contains(game),
                        "before {scope:?} {order:?}"
                    );
                }
                let i = expected.iter().position(|g| g == game);
                assert_eq!(
                    view.position(&game.system.id, game.path.strip_prefix(&game.system.root)?)?,
                    i,
                    "{scope:?} {order:?}"
                );
                assert_eq!(view.find_path(|p| root.join(p) == game.path)?, i);
                if let Some(i) = i {
                    let card = view.show(i)?[0].clone();
                    assert_eq!(view.game(&card)?, *game);
                    let initial = |j: usize| {
                        expected[j]
                            .sort_title()
                            .chars()
                            .next()
                            .unwrap()
                            .to_lowercase()
                            .next()
                    };
                    let next = (i + 1..expected.len())
                        .find(|&j| initial(j) != initial(i))
                        .unwrap_or(i);
                    let prev = (1..i)
                        .rev()
                        .find(|&j| initial(j - 1) != initial(j))
                        .unwrap_or(0);
                    assert_eq!(view.title_group(i, true)?, next);
                    assert_eq!(view.title_group(i, false)?, prev);
                }
            }
        }
    }
    let mut restored = view.query(GameScope::All, Default)?;
    assert_eq!(restored.len(), all.len());
    assert_eq!(restored.show(0)?[0].title, all[0].name);
    Ok(())
}

#[test]
fn grouped_activity_rechecks_visibility_and_filters_on_maintenance() -> Result<()> {
    let home = fixture(&[
        "psx/Top/Sub/A.chd",
        "psx/Top/Sub/B.chd",
        "psx/Top/Sub/Set.m3u",
    ])?;
    let root = home.path().join("ROMs/psx");
    fs::write(root.join("Top/Sub/Set.m3u"), "A.chd\nB.chd\n")?;
    let lists = home.path().join("ES-DE/gamelists/psx");
    fs::create_dir_all(&lists)?;
    let xml = lists.join("gamelist.xml");
    let game = "<game><path>./Top/Sub/A.chd</path><favorite>true</favorite><playcount>1</playcount></game>";
    fs::write(&xml, format!("<gameList>{game}</gameList>"))?;
    let catalog = open(home.path())?;
    let check = |filters: &[&str], expected| -> Result<()> {
        catalog.index_all_games(filters)?;
        for scope in [GameScope::Favorites, GameScope::Recent(1)] {
            let view = catalog
                .all_games_view(filters, 1)?
                .query(scope, GameOrder::Default)?;
            assert_eq!(view.len(), expected);
        }
        Ok(())
    };
    let filters = &["chd", "m3u"];
    check(filters, 1)?;
    check(&["m3u"], 0)?;
    check(&["chd"], 1)?;
    check(filters, 1)?;
    fs::remove_file(root.join("Top/Sub/A.chd"))?;
    check(filters, 0)?;
    fs::write(root.join("Top/Sub/A.chd"), [])?;
    check(filters, 1)?;
    fs::write(root.join("Top/noload.txt"), [])?;
    check(filters, 0)?;
    fs::remove_file(root.join("Top/noload.txt"))?;
    check(filters, 1)?;
    fs::write(
        xml,
        format!(
            "<gameList>{game}<folder><path>./Top</path><hidden>true</hidden></folder></gameList>"
        ),
    )?;
    catalog.invalidate();
    check(filters, 0)?;
    Ok(())
}

#[test]
fn derived_membership_and_ranks_refresh_on_save_without_reindexing() -> Result<()> {
    let home = fixture(&["gb/A.gb", "gb/B.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let open = |scope, order| catalog.all_games_view(GB, 1)?.query(scope, order);
    let mut sorted = open(GameScope::All, GameOrder::MostPlayed)?;
    let card = sorted.show(1)?[0].clone();
    let game = sorted.game(&card)?;
    let mut favorites = open(GameScope::Favorites, GameOrder::Default)?;
    assert!(favorites.is_empty());
    catalog.set_favorite(&game, true)?;
    assert_eq!(
        favorites.show(0).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        open(GameScope::Favorites, GameOrder::Default)?.show(0)?[0].title,
        "B"
    );
    let mut recent = open(GameScope::Recent(1), GameOrder::Default)?;
    assert!(recent.is_empty());
    catalog.record_play(
        &game,
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1700000000),
    )?;
    assert_eq!(
        recent.show(0).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        open(GameScope::Recent(1), GameOrder::Default)?.show(0)?[0].title,
        "B"
    );
    assert_eq!(
        open(GameScope::All, GameOrder::MostPlayed)?.show(0)?[0].title,
        "B"
    );
    assert_eq!(
        open(GameScope::All, GameOrder::Unplayed)?.position("gb", &card.path)?,
        None
    );
    Ok(())
}

#[test]
fn live_card_refresh_pins_sparse_and_derived_ranks_but_not_physical_removals() -> Result<()> {
    let home = fixture(&["gb/A.gb", "gb/B.gb", "gb/C.gb"])?;
    let catalog = open(home.path())?;
    catalog.index_all_games(GB)?;
    let mut sparse = catalog.all_games_view(GB, 3)?;
    let mut derived = catalog
        .all_games_view(GB, 3)?
        .query(GameScope::All, GameOrder::Rating)?;
    let game = sparse.games_at(&[0])?.remove(0);
    let data = Enrichment {
        name: "Zenith".into(),
        ..Default::default()
    };
    assert!(catalog.enrich(&game, &data)?.is_some());
    catalog.flush_working()?;
    for view in [&mut sparse, &mut derived] {
        view.refresh_descriptions()?;
        assert_eq!(view.position("gb", Path::new("A.gb"))?, Some(0));
        assert_eq!(view.games_at(&[0, 2])?[0].name, "Zenith");
        assert_eq!(view.show(2)?[0].title, "C");
        assert_eq!(view.title_group(0, true)?, 1);
    }
    let mut fresh = catalog.all_games_view(GB, 3)?;
    assert_eq!(fresh.show(2)?[0].title, "Zenith");
    fs::remove_file(home.path().join("ROMs/gb/B.gb"))?;
    catalog.index_game_system("gb", GB)?;
    for view in [&mut sparse, &mut derived] {
        assert_eq!(
            view.refresh_descriptions().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    Ok(())
}
