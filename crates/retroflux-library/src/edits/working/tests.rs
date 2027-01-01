use super::*;
use std::{env, process};

const LIST: &str = "ES-DE/gamelists/gb/gamelist.xml";
const REMOTE: &str = "/gb/A.webp";

fn fixture() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    fs::create_dir_all(home.join("roms/gb/sub"))?;
    fs::create_dir(home.join("ES-DE"))?;
    fs::create_dir(home.join("private"))?;
    fs::write(home.join("roms/gb/sub/A.gb"), [])?;
    Ok(dir)
}

fn open(home: &Path) -> io::Result<Catalog> {
    Catalog::open_working(
        home.join("roms"),
        ListingOptions::default(),
        &home.join("private"),
    )
}

#[cfg(windows)]
#[test]
fn working_catalog_rejects_directory_junctions() -> Result<()> {
    for name in ["roms", "ES-DE", "private"] {
        let dir = fixture()?;
        let home = dir.path();
        // Unlike symlinks, junctions need neither elevation nor developer mode.
        let output = process::Command::new("cmd.exe")
            .current_dir(home)
            .args(["/d", "/c", "mklink", "/J", "alias", name])
            .output()?;
        assert!(output.status.success(), "{output:?}");
        let path = |root| home.join(if root == name { "alias" } else { root });
        let result = Catalog::open_working(
            path("roms"),
            ListingOptions {
                data_dir: Some(path("ES-DE")),
            },
            &path("private"),
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
        assert!(!home.join("private/catalog.lock").try_exists()?);

        // Rechecking must reject even an alias to the very same directory.
        let mut catalog = open(home)?;
        catalog.root = path("roms");
        catalog.data = path("ES-DE");
        let Storage::Persistent(store) = &mut catalog.storage else {
            unreachable!()
        };
        Arc::get_mut(store).unwrap().state = path("private");
        assert!(catalog.persistent().unwrap().check(&catalog).is_err());
    }
    Ok(())
}

fn external(home: &Path, fields: &str) -> io::Result<()> {
    let file = home.join(LIST);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(
        file,
        format!("<gameList><!--keep--><game><path>./sub/A.gb</path>{fields}</game></gameList>"),
    )
}

fn first(catalog: &Catalog) -> io::Result<Game> {
    catalog.games(&["gb"]).next().expect("one physical game")
}

fn fill(catalog: &Catalog, game: &Game, state: &Path) -> io::Result<()> {
    let data = Enrichment {
        name: "Downloaded".into(),
        description: Some("New".into()),
        ..Default::default()
    };
    assert_eq!(
        catalog
            .publish_metadata(&[(game.clone(), data, Some(REMOTE.into()))], state)?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn empty_gamelists_accept_a_first_edit_in_both_storage_modes() -> Result<()> {
    for persistent in [false, true] {
        let dir = fixture()?;
        let home = dir.path();
        let path = home.join(LIST);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, [])?;
        let catalog = if persistent {
            open(home)?
        } else {
            Catalog::new(home.join("roms"), Default::default())
        };
        let game = first(&catalog)?;
        assert!(catalog.needs_metadata(&game)?);
        catalog.set_favorite(&game, true)?;
        assert_eq!(catalog.publication_pending()?, persistent);
        catalog.flush_working()?;
        drop(catalog);
        let xml = fs::read_to_string(path)?;
        assert!(xml.contains("./sub/A.gb"));
        assert!(first(&open(home)?)?.is_favorite());
    }
    Ok(())
}

#[test]
fn fresh_browsing_precedes_index_writes_and_checkpoint_retries_them() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<name>Curated</name>")?;
    let catalog = open(home)?;
    let store = catalog.persistent().unwrap();
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER reject_import BEFORE INSERT ON entries
        BEGIN SELECT RAISE(ABORT,'disk full'); END",
    )?;
    let game = first(&catalog)?;
    assert_eq!(game.name, "Curated");
    // The third and fourth folder reads cross the observation bound.
    assert_eq!(first(&catalog)?.name, "Curated");
    assert!(!catalog.publication_pending()?);
    assert!(catalog.checkpoint().is_err());
    assert!(catalog.set_favorite(&game, true).is_err());
    store.db()?.execute_batch("DROP TRIGGER reject_import")?;
    catalog.checkpoint()?;
    let count: i64 =
        store
            .db()?
            .query_row("SELECT count(*) FROM entries WHERE present=1", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 2);
    drop(catalog);
    let reopened = open(home)?;
    reopened.persistent().unwrap().db()?.execute_batch(
        "CREATE TEMP TRIGGER reject_reimport BEFORE UPDATE ON entries
        BEGIN SELECT RAISE(ABORT,'unexpected update'); END",
    )?;
    let game = first(&reopened)?;
    assert_eq!(game.name, "Curated");
    assert!(!game.is_favorite());
    reopened.flush_working()?;
    Ok(())
}

#[test]
fn an_unrelated_index_failure_does_not_prevent_activity_or_publication() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    // An embedder can bring a validated game from a previous session.
    let game = first(&Catalog::new(home.join("roms"), Default::default()))?;
    let catalog = open(home)?;
    fs::create_dir(home.join("roms/gba"))?;
    fs::write(home.join("roms/gba/B.gba"), [])?;
    let store = catalog.persistent().unwrap();
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER reject_gba BEFORE INSERT ON entries WHEN new.system='gba'
        BEGIN SELECT RAISE(ABORT,'index failed'); END",
    )?;
    let other = catalog
        .metadata_games(&["gba"], Some("gba"))
        .next()
        .unwrap()?;
    assert_eq!(other.name, "B");
    catalog.set_favorite(&game, true)?;
    assert!(catalog.checkpoint().is_err());
    assert!(!catalog.publication_pending()?);
    assert!(fs::read_to_string(home.join(LIST))?.contains("<favorite>true</favorite>"));
    Ok(())
}

#[test]
fn failed_import_does_not_hide_another_system() -> Result<()> {
    for warm in [false, true] {
        let dir = fixture()?;
        let home = dir.path();
        external(home, "<name>Curated</name>")?;
        if warm {
            let previous = open(home)?;
            first(&previous)?;
            previous.flush_working()?;
        }
        fs::create_dir(home.join("roms/gba"))?;
        fs::write(home.join("roms/gba/B.gba"), [])?;
        let catalog = open(home)?;
        let store = catalog.persistent().unwrap();
        store.db()?.execute_batch(
            "CREATE TEMP TRIGGER reject_gba BEFORE INSERT ON entries WHEN new.system='gba'
            BEGIN SELECT RAISE(ABORT,'index failed'); END",
        )?;
        let game = |id| {
            catalog
                .metadata_games(&["gb", "gba"], Some(id))
                .next()
                .unwrap()
        };
        assert_eq!(game("gba")?.name, "B");
        assert_eq!(game("gb")?.name, "Curated");
        assert!(catalog.checkpoint().is_err());
        store.db()?.execute_batch("DROP TRIGGER reject_gba")?;
        catalog.flush_working()?;
        drop(catalog);
        let reopened = open(home)?;
        assert_eq!(reopened.all_games_report(&["gb", "gba"])?.games.len(), 2);
    }
    Ok(())
}

#[test]
fn late_inventory_cannot_undo_a_completed_scan_across_import() -> Result<()> {
    for checkpoint in [false, true] {
        let dir = fixture()?;
        let catalog = open(dir.path())?;
        let root = catalog.read_root(&["gb"])?;
        let crate::Entry::Folder(folder) = &root[0] else {
            panic!("expected system")
        };
        let system = &folder.system;
        let store = catalog.persistent().unwrap();
        store.list(&catalog, system)?;
        let scan = || -> io::Result<_> {
            let mut scan = store.begin_scan(system, Path::new("sub"))?.unwrap();
            scan.listed(Path::new("sub"));
            Ok(scan)
        };
        let stale = scan()?;
        let mut fresh = scan()?;
        fresh.file(Path::new("sub/A.gb"), true);
        fresh.file(Path::new("sub/B.gb"), true);
        store.observe(&catalog, system, fresh)?;
        if checkpoint {
            catalog.checkpoint()?;
        }
        store.observe(&catalog, system, stale)?;
        catalog.checkpoint()?;
        let count: i64 = store.db()?.query_row(
            "SELECT count(*) FROM entries WHERE present=1 AND kind='game'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 2);
    }
    Ok(())
}

#[test]
fn first_edit_includes_curated_base_before_any_checkpoint() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<name>Original</name><playcount>7</playcount>")?;
    let catalog = open(home)?;
    let game = first(&catalog)?;
    let played = catalog.record_play(&game, SystemTime::now())?;
    assert_eq!(played.play_count(), 8);
    drop(catalog);
    let reopened = open(home)?;
    assert_eq!(first(&reopened)?.play_count(), 8);
    reopened.flush_working()?;
    assert!(fs::read_to_string(home.join(LIST))?.contains("<name>Original</name>"));
    Ok(())
}

#[test]
fn rollback_journal_reopens_after_failed_transaction() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let open = || {
        Catalog::open_mode(
            home.join("roms"),
            Default::default(),
            &home.join("private"),
            "delete",
        )
    };
    let catalog = open()?;
    let game = first(&catalog)?;
    catalog.set_favorite(&game, true)?;
    catalog.persistent().unwrap().db()?.execute_batch(
        "CREATE TEMP TRIGGER full_disk BEFORE INSERT ON edits
        WHEN (SELECT kind FROM entries WHERE entry_id=new.entry_id)='folder'
        BEGIN SELECT RAISE(ABORT,'write failed'); END",
    )?;
    assert!(catalog.record_play(&game, SystemTime::now()).is_err());
    drop(catalog);
    let catalog = open()?;
    assert_eq!(first(&catalog)?.play_count(), 0);
    assert!(first(&catalog)?.is_favorite());
    catalog.flush_working()?;
    let xml = fs::read_to_string(home.join(LIST))?;
    assert!(xml.contains("<favorite>true</favorite>"));
    assert!(!xml.contains("lastplayed"));
    Ok(())
}

#[test]
fn deferred_play_survives_reopen_and_acknowledgement_failure() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    let updated = catalog.record_play(&game, SystemTime::now())?;
    assert_eq!(updated.play_count(), 1);
    assert!(!home.join("ES-DE/gamelists").exists());
    assert!(catalog.publication_pending()?);
    drop(catalog);
    let catalog = open(home)?;
    assert_eq!(first(&catalog)?.play_count(), 1);
    catalog.persistent().unwrap().db()?.execute_batch(
        "CREATE TEMP TRIGGER fail_ack BEFORE DELETE ON edits
        BEGIN SELECT RAISE(ABORT,'acknowledgement interrupted'); END",
    )?;
    assert!(catalog.flush_working().is_err());
    assert!(catalog.publication_pending()?);
    let published = fs::read(home.join(LIST))?;
    drop(catalog);
    let catalog = open(home)?;
    catalog.flush_working()?;
    assert!(!catalog.publication_pending()?);
    assert_eq!(fs::read(home.join(LIST))?, published);
    drop(catalog);
    let xml = Catalog::new(home.join("roms"), ListingOptions::default());
    assert_eq!(first(&xml)?.play_count(), 1);
    Ok(())
}

#[test]
fn crash_at_rename() -> Result<()> {
    const PHASE: &str = "RETROFLUX_TEST_WORKING_CRASH";
    if let Ok(phase) = env::var(PHASE) {
        let mut catalog = open(&env::current_dir()?)?;
        catalog.record_play(&first(&catalog)?, SystemTime::now())?;
        catalog.on_save = match phase.as_str() {
            "before" => |p| {
                if matches!(p, SavePoint::Prepared) {
                    process::exit(76)
                }
            },
            _ => |p| {
                if matches!(p, SavePoint::Replaced(_)) {
                    process::exit(76)
                }
            },
        };
        catalog.flush_working()?;
        panic!("expected interruption");
    }
    for phase in ["before", "after", "diverged"] {
        let dir = fixture()?;
        let home = dir.path();
        external(home, "<playcount>4</playcount>")?;
        let output = process::Command::new(env::current_exe()?)
            .args(["--exact", "edits::working::tests::crash_at_rename"])
            .current_dir(home)
            .env(PHASE, phase)
            .output()?;
        assert_eq!(output.status.code(), Some(76), "{output:?}");
        if phase == "diverged" {
            external(home, "<playcount>8</playcount>")?;
        }
        let xml = fs::read(home.join(LIST))?;
        let catalog = open(home)?;
        if phase == "after" {
            assert_eq!(first(&catalog)?.play_count(), 5);
            catalog.flush_working()?;
            assert!(!catalog.publication_pending()?);
        } else {
            assert!(first(&catalog).is_err());
            assert!(catalog.flush_working().is_err());
            assert!(catalog.publication_pending()?);
        }
        assert_eq!(fs::read(home.join(LIST))?, xml);
    }
    Ok(())
}

// Use one-shot channels: an early error drops the sender, and the deadline
// also catches a publisher that accidentally holds the writer while staging.
fn append_during(catalog: &Catalog, game: &Game, recover: bool) -> Result<()> {
    use std::{cell::Cell, sync::mpsc};
    type Hook = (bool, mpsc::Sender<()>, mpsc::Receiver<()>);
    thread_local! { static HOOK: Cell<Option<Hook>> = const { Cell::new(None) }; }
    const TIMEOUT: Duration = Duration::from_secs(5);
    let mut publisher = catalog.clone();
    publisher.on_save = |p| {
        let Some((recover, ready, done)) = HOOK.take() else {
            return;
        };
        if matches!(
            (recover, &p),
            (false, SavePoint::Prepared) | (true, SavePoint::Inspecting(_))
        ) {
            ready.send(()).unwrap();
            done.recv_timeout(TIMEOUT)
                .expect("activity blocked behind file publication");
        } else {
            HOOK.set(Some((recover, ready, done)));
        }
    };
    let (ready, started) = mpsc::channel();
    let (done, finish) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        HOOK.set(Some((recover, ready, finish)));
        publisher.checkpoint()
    });
    started.recv_timeout(TIMEOUT)?;
    let updated = catalog.record_play(game, SystemTime::now());
    done.send(())?;
    worker.join().unwrap()?;
    assert_eq!(updated?.play_count(), 2);
    assert!(catalog.publication_pending()?);
    Ok(())
}

#[test]
fn recovery_retries_when_a_new_activity_crosses_the_file_read() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    catalog.record_play(&game, SystemTime::now())?;
    let store = catalog.persistent().unwrap();
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER fail_ack BEFORE DELETE ON edits
        BEGIN SELECT RAISE(ABORT,'acknowledgement interrupted'); END",
    )?;
    assert!(catalog.checkpoint().is_err());
    store.db()?.execute_batch("DROP TRIGGER fail_ack")?;
    append_during(&catalog, &game, true)?;
    catalog.flush_working()?;
    assert_eq!(first(&catalog)?.play_count(), 2);
    Ok(())
}

#[test]
fn activity_and_publication_leave_authored_metadata_untouched() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    fs::create_dir_all(home.join(LIST).parent().unwrap())?;
    fs::write(
        home.join(LIST),
        "<gameList><folder><path>./sub</path><name>Folder</name></folder>
        <game><path>./sub/A.gb</path><name>Curated</name><desc>Keep</desc></game></gameList>",
    )?;
    let catalog = open(home)?;
    let game = first(&catalog)?;
    catalog.checkpoint()?;
    catalog.persistent().unwrap().db()?.execute_batch(
        "CREATE TEMP TRIGGER reject_insert BEFORE INSERT ON metadata
        BEGIN SELECT RAISE(ABORT,'unexpected metadata insert'); END;
        CREATE TEMP TRIGGER reject_update BEFORE UPDATE ON metadata
        BEGIN SELECT RAISE(ABORT,'unexpected metadata update'); END;
        CREATE TEMP TRIGGER reject_delete BEFORE DELETE ON metadata
        BEGIN SELECT RAISE(ABORT,'unexpected metadata delete'); END;",
    )?;
    catalog.set_favorite(&game, true)?;
    catalog.record_play(&game, SystemTime::now())?;
    append_during(&catalog, &game, false)?;
    catalog.flush_working()?;
    let updated = first(&catalog)?;
    assert_eq!(updated.name, "Curated");
    assert!(updated.is_favorite());
    assert_eq!(updated.play_count(), 2);
    assert!(fs::read_to_string(home.join(LIST))?.contains("<desc>Keep</desc>"));
    Ok(())
}

#[test]
fn concurrent_suffix_survives_prepared_prefix() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    let now = SystemTime::now();
    catalog.record_play(&game, now)?;
    catalog.finish_play(&game, now, Duration::from_secs(60))?;
    catalog.set_favorite(&game, true)?;
    append_during(&catalog, &game, false)?;
    assert!(fs::read_to_string(home.join(LIST))?.contains("<playcount>1</playcount>"));
    assert_eq!(first(&catalog)?.play_count(), 2);
    catalog.flush_working()?;
    drop(catalog);
    let portable = first(&Catalog::new(home.join("roms"), Default::default()))?;
    assert_eq!(portable.play_count(), 2);
    assert_eq!(portable.play_time().as_secs(), 60);
    assert!(portable.is_favorite());
    Ok(())
}

#[test]
fn external_change_rebases_activity_but_retires_fill_with_artwork() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    fill(&catalog, &game, home)?;
    catalog.record_play(&game, SystemTime::now())?;
    drop(catalog);
    external(
        home,
        "<name>External</name><playcount>007</playcount><extra>keep</extra>",
    )?;
    let catalog = open(home)?;
    assert_eq!(first(&catalog)?.play_count(), 8);
    assert_eq!(first(&catalog)?.name, "External");
    catalog.flush_working()?;
    let xml = fs::read_to_string(home.join(LIST))?;
    assert!(xml.contains("<!--keep-->") && xml.contains("<extra>keep</extra>"));
    assert!(!xml.contains("Downloaded"));
    assert!(!catalog.publish_artwork(&game, REMOTE, b"image", home)?);
    Ok(())
}

#[test]
fn existing_media_disqualifies_pending_fill_even_without_xml_changes() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    fill(&catalog, &game, home)?;
    drop(catalog);
    let image = home.join("ES-DE/downloaded_media/gb/miximages/sub/A.webp");
    fs::create_dir_all(image.parent().unwrap())?;
    fs::write(&image, b"original")?;
    let catalog = open(home)?;
    catalog.flush_working()?;
    assert_eq!(first(&catalog)?.name, "A");
    assert!(!home.join(LIST).exists());
    assert_eq!(fs::read(image)?, b"original");
    Ok(())
}

fn pending_images(catalog: &Catalog) -> Result<i64> {
    Ok(catalog.persistent().unwrap().db()?.query_row(
        "SELECT count(*) FROM pending_art",
        [],
        |r| r.get(0),
    )?)
}

#[test]
fn working_cleanup_survives_rollback_and_flushes_the_tail() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    fs::write(home.join("roms/gb/sub/B.gb"), [])?;
    let catalog = open(home)?;
    let games = catalog.games(&["gb"]).collect::<io::Result<Vec<_>>>()?;
    for game in &games {
        fill(&catalog, game, home)?;
    }
    catalog.flush_working()?;
    for game in &games {
        assert!(catalog.publish_artwork(game, REMOTE, b"image", home)?);
    }
    assert_eq!(pending_images(&catalog)?, 2);
    let store = catalog.persistent().unwrap();
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER fail_cleanup BEFORE DELETE ON pending_art
        BEGIN SELECT RAISE(ABORT,'cleanup interrupted'); END",
    )?;
    assert!(catalog.flush_working().is_err());
    assert_eq!(pending_images(&catalog)?, 2);
    store.db()?.execute_batch("DROP TRIGGER fail_cleanup")?;
    catalog.flush_working()?;
    assert_eq!(pending_images(&catalog)?, 0);
    Ok(())
}

#[test]
fn working_cleanup_after_lost_batch_never_overwrites_installed_media() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    fill(&catalog, &game, home)?;
    catalog.flush_working()?;
    assert!(catalog.publish_artwork(&game, REMOTE, b"original", home)?);
    drop(catalog);
    let reopened = open(home)?;
    assert_eq!(pending_images(&reopened)?, 1);
    assert!(!reopened.publish_artwork(&game, REMOTE, b"replacement", home)?);
    assert_eq!(pending_images(&reopened)?, 0);
    assert_eq!(
        fs::read(home.join("ES-DE/downloaded_media/gb/miximages/sub/A.webp"))?,
        b"original"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_new_ambiguous_system_blocks_install_even_after_publication() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    fill(&catalog, &game, home)?;
    catalog.flush_working()?;
    let alias = home.join("roms/GB");
    // Case-insensitive volumes cannot represent two separate directories.
    if alias.exists() {
        return Ok(());
    }
    fs::create_dir(&alias)?;
    assert!(
        catalog
            .publish_artwork(&game, REMOTE, b"image", home)
            .is_err()
    );
    assert!(!game.system.media.exists());
    fs::remove_dir(alias)?;
    assert!(catalog.publish_artwork(&game, REMOTE, b"image", home)?);
    Ok(())
}

#[test]
fn deferred_image_requires_matching_published_description_not_matching_activity() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    let game = first(&catalog)?;
    fill(&catalog, &game, home)?;
    assert!(!catalog.publish_artwork(&game, REMOTE, b"early", home)?);
    catalog.flush_working()?;
    catalog.record_play(&game, SystemTime::now())?;
    assert_eq!(
        catalog.metadata_needs(std::slice::from_ref(&game), home)?,
        [MetadataNeed::Artwork(REMOTE.into())]
    );
    assert!(!catalog.publish_artwork(&game, "/wrong", b"wrong", home)?);
    assert!(catalog.publish_artwork(&game, REMOTE, b"original", home)?);
    assert!(!catalog.publish_artwork(&game, REMOTE, b"replace", home)?);
    assert_eq!(
        fs::read(home.join("ES-DE/downloaded_media/gb/miximages/sub/A.webp"))?,
        b"original"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn inherited_descriptor_does_not_extend_the_catalog_session() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let catalog = open(home)?;
    // Model a concurrent child between fork and exec, without relying on timing.
    let session = &catalog.persistent().unwrap().session;
    let inherited = session.lock.as_ref().unwrap().try_clone()?;
    let last = catalog.clone();
    drop(catalog);
    assert_eq!(open(home).err().unwrap().kind(), io::ErrorKind::WouldBlock);
    drop(last);
    let reopened = open(home)?;
    drop(inherited);
    reopened.flush_working()?;
    Ok(())
}

#[test]
fn a_busy_catalog_lock_reports_would_block() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    let owner = fs::File::create(home.join("private/catalog.lock"))?;
    owner.try_lock()?;
    assert_eq!(open(home).err().unwrap().kind(), io::ErrorKind::WouldBlock);
    Ok(())
}

#[test]
fn closed_library_can_reconcile_but_never_silently_reset() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<playcount>4</playcount>")?;
    let catalog = open(home)?;
    let game = first(&catalog)?;
    assert_eq!(open(home).err().unwrap().kind(), io::ErrorKind::WouldBlock);
    catalog.record_play(&game, SystemTime::now())?;
    drop(catalog);
    for invalid in [
        "<gameList>",
        "<gameList/>",
        "<gameList><game><path>sub/A.gb</path><playcount>bad</playcount></game></gameList>",
    ] {
        fs::write(home.join(LIST), invalid)?;
        let catalog = open(home)?;
        assert!(first(&catalog).is_err());
        assert!(catalog.flush_working().is_err());
        assert!(catalog.publication_pending()?);
        assert_eq!(fs::read_to_string(home.join(LIST))?, invalid);
    }
    fs::rename(home.join("roms"), home.join("removed"))?;
    fs::create_dir(home.join("roms"))?;
    assert!(open(home).is_err());
    Ok(())
}

#[test]
fn forced_refresh_fences_an_observation_of_the_replaced_snapshot() -> Result<()> {
    let dir = fixture()?;
    let catalog = open(dir.path())?;
    let root = catalog.read_root(&["gb"])?;
    let crate::Entry::Folder(folder) = &root[0] else {
        panic!("expected system")
    };
    let system = &folder.system;
    let store = catalog.persistent().unwrap();
    store.list(&catalog, system)?;
    let mut stale = store.begin_scan(system, Path::new("sub"))?.unwrap();
    stale.listed(Path::new("sub"));
    stale.file(Path::new("sub/stale.gb"), true);
    catalog.invalidate();
    store.list(&catalog, system)?;
    store.observe(&catalog, system, stale)?;
    let count: i64 =
        store
            .db()?
            .query_row("SELECT count(*) FROM entries WHERE present=1", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn forced_refresh_can_supersede_an_unindexable_clean_snapshot() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<name>Old</name>")?;
    let catalog = open(home)?;
    assert_eq!(first(&catalog)?.name, "Old");
    let store = catalog.persistent().unwrap();
    store.db()?.execute_batch(
        "CREATE TEMP TRIGGER reject_old BEFORE INSERT ON metadata WHEN new.title='Old'
        BEGIN SELECT RAISE(ABORT,'stale row'); END",
    )?;
    assert!(catalog.checkpoint().is_err());
    external(home, "<name>New</name>")?;
    catalog.invalidate();
    assert_eq!(first(&catalog)?.name, "New");
    catalog.flush_working()?;
    Ok(())
}

#[test]
fn explicit_refresh_before_first_read_bypasses_same_stamp() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<name>Old</name>")?;
    let previous = open(home)?;
    assert_eq!(first(&previous)?.name, "Old");
    previous.flush_working()?;
    drop(previous);
    let path = home.join(LIST);
    let modified = path.metadata()?.modified()?;
    external(home, "<name>New</name>")?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    let catalog = open(home)?;
    catalog.invalidate();
    assert_eq!(first(&catalog)?.name, "New");
    Ok(())
}
