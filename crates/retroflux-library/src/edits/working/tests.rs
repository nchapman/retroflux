#![cfg(unix)]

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
    catalog.working.as_ref().unwrap().db()?.execute_batch(
        "CREATE TEMP TRIGGER full_disk BEFORE INSERT ON edits WHEN new.kind='folder'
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
    catalog.working.as_ref().unwrap().db()?.execute_batch(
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
                if matches!(p, SavePoint::Replaced) {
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
    let store = catalog.working.as_ref().unwrap();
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
    Ok(catalog.working.as_ref().unwrap().db()?.query_row(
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
    let store = catalog.working.as_ref().unwrap();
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
fn explicit_refresh_before_first_read_bypasses_same_stamp() -> Result<()> {
    let dir = fixture()?;
    let home = dir.path();
    external(home, "<name>Old</name>")?;
    assert_eq!(first(&open(home)?)?.name, "Old");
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
