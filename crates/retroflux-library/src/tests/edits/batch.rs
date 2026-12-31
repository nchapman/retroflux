use super::*;
use crate::MetadataNeed::*;
use crate::edits::SavePoint;
use std::{env, process};

const REMOTE: &str = "/images/ab/test.webp";

fn update(game: &Game) -> (Game, Enrichment, Option<String>) {
    (
        game.clone(),
        Enrichment {
            name: "New & improved".into(),
            description: Some("A <test>".into()),
            rating: Some(0.),
            developer: Some("unknown".into()),
            ..Default::default()
        },
        Some(REMOTE.into()),
    )
}

fn need(catalog: &Catalog, game: &Game, state: &Path) -> MetadataNeed {
    catalog
        .metadata_needs(std::slice::from_ref(game), state)
        .unwrap()
        .pop()
        .unwrap()
}

#[cfg(feature = "sqlite-bench")]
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

#[cfg(feature = "sqlite-bench")]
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

#[cfg(feature = "sqlite-bench")]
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
fn eligibility_is_reused_across_batches_and_images_only_for_one_generation() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "gb/B.gb"]);
    let games = catalog
        .games(&["*"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let [a, b] = games.as_slice() else { panic!() };
    gamelist(
        home.path(),
        "<game><path>./B.gb</path><name>B</name></game>",
    );
    let reads = || crate::metadata::ELIGIBILITY_READS.with(|count| count.get());
    let before = reads();
    assert_eq!(need(&catalog, a, state.path()), Identify);
    assert_eq!(need(&catalog.clone(), b, state.path()), Identify);
    assert_eq!(reads() - before, 1);
    catalog.invalidate();
    assert_eq!(need(&catalog, a, state.path()), Identify);
    assert_eq!(reads() - before, 2);
    catalog
        .publish_metadata(&[update(a), update(b)], state.path())
        .unwrap();
    let before = reads();
    for game in &games {
        assert_eq!(need(&catalog, game, state.path()), Artwork(REMOTE.into()));
        assert!(
            catalog
                .publish_artwork(game, REMOTE, b"image", state.path())
                .unwrap()
        );
        assert_eq!(need(&catalog, game, state.path()), Present);
    }
    assert_eq!(reads() - before, 1);
}

#[test]
fn curated_preflight_skips_xml_only_without_a_pending_image() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "gb/B.gb"]);
    gamelist(
        home.path(),
        "<game><path>A.gb</path><desc>Mine</desc></game>",
    );
    let games = catalog
        .games(&["*"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let [a, b] = games.as_slice() else { panic!() };
    let reads = || crate::metadata::ELIGIBILITY_READS.with(|count| count.get());
    let before = reads();
    assert_eq!(need(&catalog, a, state.path()), Present);
    assert_eq!(
        reads(),
        before,
        "a populated listing should not need another scan"
    );
    let saved = catalog
        .publish_metadata(&[update(b)], state.path())
        .unwrap();
    let before = reads();
    assert_eq!(need(&catalog, a, state.path()), Present);
    assert_eq!(reads(), before, "another game's receipt is unrelated");
    assert_eq!(
        need(&catalog, &saved[0], state.path()),
        Artwork(REMOTE.into())
    );
    assert_eq!(reads(), before + 1);
}

#[test]
fn bare_selection_can_decline_from_a_current_listing_but_not_after_reload() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    gamelist(home.path(), "<game><path>A.gb</path><name>B</name></game>");
    let listed = first(&catalog);
    let bare = Game::new(listed.path.clone(), listed.system.clone());
    let reads = || crate::metadata::ELIGIBILITY_READS.with(|count| count.get());
    let before = reads();
    assert_eq!(need(&catalog, &bare, state.path()), Present);
    assert_eq!(
        reads(),
        before,
        "a warm selection should not need a second index"
    );

    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let stamp = path.metadata().unwrap().modified().unwrap();
    gamelist(home.path(), "<game><path>A.gb</path><name>A</name></game>");
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    // Same-stamp external edits are invisible to the listing until reload.
    // The shortcut may only suppress IO; it must not authorize any request.
    assert_eq!(need(&catalog, &bare, state.path()), Present);
    assert_eq!(reads(), before);
    catalog.invalidate();
    assert_eq!(need(&catalog, &bare, state.path()), Identify);
    let refreshed = first(&catalog);
    assert_eq!(need(&catalog, &refreshed, state.path()), Identify);
    assert_eq!(need(&catalog, &listed, state.path()), Identify);
}

#[test]
fn repeated_path_fields_cannot_bypass_the_eligibility_index_limit() {
    use std::fmt::Write;
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let mut xml = String::from("<game>");
    for i in 0..=100_000 {
        write!(xml, "<path>{i}.gb</path>").unwrap();
    }
    xml.push_str("</game>");
    gamelist(home.path(), &xml);
    let error = catalog.metadata_needs(&[game], state.path()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(catalog.eligibility.lock().unwrap().is_none());
}

#[test]
fn cached_authorization_checks_the_current_path_not_the_callers_old_stat() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    gamelist(home.path(), "<game><path>./A.gb</path></game>");
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let old = path.metadata().unwrap();
    assert_eq!(need(&catalog, &game, state.path()), Identify);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>Mine</name></game>",
    );
    let _guard = catalog.lock_writer().unwrap();
    match catalog.inspect(&path, Some(&old), &game.system.root, &[Path::new("A.gb")]) {
        Ok(probes) => assert!(!probes[0].eligible()),
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
    }
}

#[test]
fn replacing_xml_during_inspection_cannot_cache_another_files_decisions() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>B</name></game>",
    );
    catalog.on_save = |point| {
        if let SavePoint::Inspecting(path) = point {
            fs::rename(path, path.with_extension("saved")).unwrap();
            fs::write(path, "<gameList/>").unwrap();
        }
    };
    let error = catalog
        .metadata_needs(std::slice::from_ref(&game), state.path())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    catalog.on_save = |_| {};
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    fs::rename(path.with_extension("saved"), &path).unwrap();
    assert_eq!(need(&catalog, &game, state.path()), Present);
}

#[test]
fn matching_size_and_mtime_cannot_authorize_replacing_a_curated_game() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let xml = "<game><path>./A.gb</path><name>A</name></game>";
    gamelist(home.path(), xml);
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let stamp = path.metadata().unwrap().modified().unwrap();
    assert_eq!(need(&catalog, &game, state.path()), Identify);
    gamelist(home.path(), &xml.replace(">A<", ">B<"));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    assert!(
        catalog
            .publish_metadata(&[update(&game)], state.path())
            .unwrap()
            .is_empty()
    );
    assert_eq!(need(&catalog, &game, state.path()), Present);
}

#[test]
fn batch_rechecks_current_records_and_media_with_one_replacement() {
    static REPLACEMENTS: AtomicUsize = AtomicUsize::new(0);
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut catalog = library(
        home.path(),
        &["gb/A.gb", "gb/B.gb", "gb/C.gb", "gb/D.gb", "gb/E.gb"],
    );
    let games = catalog
        .games(&["*"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let [a, b, c, d, e] = games.as_slice() else {
        panic!()
    };
    const CURATED: &str = "<!-- keep --><game><desc>mine</desc><path>./C.gb</path></game>";
    gamelist(home.path(), CURATED);
    assert_eq!(
        catalog.metadata_needs(&games, state.path()).unwrap(),
        [Identify, Identify, Present, Identify, Identify]
    );
    catalog.clone().set_favorite(a, true).unwrap();
    files(&b.system.media, &["videos/B.mp4"]);
    fs::remove_file(&d.path).unwrap();
    catalog.on_save = |point| {
        if matches!(point, SavePoint::Replaced) {
            REPLACEMENTS.fetch_add(1, Ordering::Relaxed);
        }
    };
    let mut text = update(e);
    text.2 = None;
    let saved = catalog
        .publish_metadata(
            &[text, update(c), update(d), update(b), update(a), update(a)],
            state.path(),
        )
        .unwrap();
    assert_eq!(REPLACEMENTS.load(Ordering::Relaxed), 1);
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].path, e.path);
    assert_eq!(saved[1].path, a.path);
    assert!(saved[1].is_favorite());
    assert_eq!(catalog.favorites(&["*"]).unwrap(), [saved[1].clone()]);
    assert!(
        fs::read_to_string(catalog.data.join("gamelists/gb/gamelist.xml"))
            .unwrap()
            .contains(CURATED)
    );
    assert_eq!(
        catalog.metadata_needs(&games, state.path()).unwrap(),
        [Artwork(REMOTE.into()), Present, Present, Present, Present]
    );
    assert!(
        catalog
            .publish_metadata(&[update(a)], state.path())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn restart_on_either_side_of_text_publication() {
    const PHASE: &str = "RETROFLUX_TEST_BATCH_INTERRUPTION";
    if let Ok(phase) = env::var(PHASE) {
        let home = env::current_dir().unwrap();
        let mut catalog = Catalog::new(home.join("ROMs"), Default::default());
        catalog.on_save = match phase.as_str() {
            "before" => |point| {
                if matches!(point, SavePoint::Verified(_)) {
                    process::exit(77)
                }
            },
            "after" => |point| {
                if matches!(point, SavePoint::Replaced) {
                    process::exit(77)
                }
            },
            _ => panic!(),
        };
        catalog
            .publish_metadata(&[update(&first(&catalog))], &home.join("state"))
            .unwrap();
        panic!("missed interruption");
    }
    for phase in ["before", "after"] {
        let home = tempfile::tempdir().unwrap();
        let catalog = library(home.path(), &["gb/Set/A.gb.zst"]);
        let game = first(&catalog);
        let state = home.path().join("state");
        fs::create_dir(&state).unwrap();
        let output = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::edits::batch::restart_on_either_side_of_text_publication",
            ])
            .current_dir(home.path())
            .env(PHASE, phase)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(77), "{output:?}");
        let pending = || fs::read_dir(state.join("pending-art")).unwrap().count();
        assert_eq!(pending(), 1);
        if phase == "before" {
            assert_eq!(need(&catalog, &game, &state), Identify);
            assert_eq!(pending(), 0);
            assert!(
                !catalog
                    .publish_artwork(&game, REMOTE, b"test", &state)
                    .unwrap()
            );
        } else {
            let description = first(&catalog);
            catalog.clone().set_favorite(&game, true).unwrap();
            let latest = catalog.record_play(&game, SystemTime::now()).unwrap();
            assert_eq!(need(&catalog, &game, &state), Artwork(REMOTE.into()));
            let mut merged = game.clone();
            merged.merge_activity(&latest);
            assert_eq!(merged.name, game.name);
            merged.merge_descriptions(&description);
            assert_eq!(merged, latest);
            let mut reverse = description;
            reverse.merge_activity(&latest);
            assert_eq!(reverse, latest);
            assert!(
                !catalog
                    .publish_artwork(&game, "other", b"wrong", &state)
                    .unwrap()
            );
            assert!(
                catalog
                    .publish_artwork(&game, REMOTE, b"right", &state)
                    .unwrap()
            );
            assert_eq!(
                fs::read(game.system.media.join("miximages/Set/A.webp")).unwrap(),
                b"right"
            );
            assert_eq!(pending(), 0);
        }
    }
}

#[test]
fn retired_receipts_cannot_be_replayed_when_a_blocker_disappears() {
    for blocker in [
        "parent",
        "flag",
        "media",
        "changed",
        "duplicate",
        "noload",
        "corrupt",
    ] {
        let home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let catalog = library(home.path(), &["gb/Set/A.gb"]);
        let game = first(&catalog);
        catalog
            .publish_metadata(&[update(&game)], state.path())
            .unwrap();
        let list = catalog.data.join("gamelists/gb/gamelist.xml");
        let xml = fs::read_to_string(&list).unwrap();
        let image = game.system.media.join("miximages/Set/A.webp");
        let noload = game.system.root.join("Set/noload.txt");
        let pending = state.path().join("pending-art");
        let replace = |old: &str, new: &str| fs::write(&list, xml.replace(old, new)).unwrap();
        match blocker {
            "parent" => replace(
                "</gameList>",
                "<folder><nomultiscrape>true</nomultiscrape><path>Set</path></folder></gameList>",
            ),
            "flag" => replace("</game>", "<hidden>true</hidden></game>"),
            "media" => {
                fs::create_dir_all(image.parent().unwrap()).unwrap();
                fs::write(&image, b"mine").unwrap();
            }
            "changed" => replace("improved", "curated"),
            "duplicate" => replace("</game>", "<desc>mine</desc></game>"),
            "noload" => fs::write(&noload, []).unwrap(),
            "corrupt" => {
                let file = fs::read_dir(&pending).unwrap().next().unwrap().unwrap();
                fs::write(file.path(), vec![0; 4096]).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            !catalog
                .publish_artwork(&game, REMOTE, b"new", state.path())
                .unwrap(),
            "{blocker}"
        );
        assert_eq!(fs::read_dir(pending).unwrap().count(), 0, "{blocker}");
        if blocker == "media" {
            assert_eq!(fs::read(&image).unwrap(), b"mine");
            fs::remove_file(image).unwrap();
        }
        if blocker == "noload" {
            fs::remove_file(noload).unwrap();
        }
        fs::write(list, xml).unwrap();
        assert_eq!(need(&catalog, &game, state.path()), Present);
    }
}

#[test]
fn invalid_batches_and_unavailable_receipt_storage_do_not_publish_text() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "nes/B.nes"]);
    let games = catalog
        .games(&["*"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    assert!(catalog.metadata_needs(&games, state.path()).is_err());
    assert!(
        catalog
            .publish_metadata(&[update(&games[0]), update(&games[1])], state.path())
            .is_err()
    );
    let mut invalid = update(&games[0]);
    invalid.2 = Some("x".repeat(4096));
    assert!(catalog.publish_metadata(&[invalid], state.path()).is_err());
    let pending = state.path().join("pending-art");
    fs::create_dir_all(&pending).unwrap();
    for i in 0..1024 {
        fs::write(pending.join(i.to_string()), []).unwrap();
    }
    assert!(
        catalog
            .publish_metadata(&[update(&games[0])], state.path())
            .is_err()
    );
    assert!(!catalog.data.join("gamelists/gb/gamelist.xml").exists());
}

#[test]
fn identical_descriptions_and_stems_do_not_make_receipts_interchangeable() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/One/A.gb", "gb/Two/A.gb"]);
    let games = catalog
        .games(&["*"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let updates = games.iter().map(update).collect::<Vec<_>>();
    catalog.publish_metadata(&updates, state.path()).unwrap();
    let files = fs::read_dir(state.path().join("pending-art"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 2);
    fs::copy(&files[0], &files[1]).unwrap();
    let needs = catalog.metadata_needs(&games, state.path()).unwrap();
    assert!(needs.contains(&Present));
    assert!(needs.contains(&Artwork(REMOTE.into())));
}

#[cfg(unix)]
#[test]
fn a_link_cannot_redirect_receipt_reads_or_writes() {
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    symlink(&catalog.root, state.path().join("pending-art")).unwrap();
    assert!(
        catalog
            .metadata_needs(std::slice::from_ref(&game), state.path())
            .is_err()
    );
    assert!(
        catalog
            .publish_metadata(&[update(&game)], state.path())
            .is_err()
    );
    assert!(!catalog.data.exists());
    assert_eq!(fs::read_dir(&catalog.root).unwrap().count(), 1);
}

#[test]
fn reopened_catalog_fences_a_staged_metadata_publication() {
    use std::sync::Barrier;
    static GATE: Barrier = Barrier::new(2);
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut old = library(home.path(), &["gb/A.gb"]);
    let game = first(&old);
    old.on_save = |point| {
        if matches!(point, SavePoint::Verified(_)) {
            GATE.wait();
            GATE.wait();
        }
    };
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| {
            let _lease = old.metadata_lease().unwrap();
            old.publish_metadata(&[update(&game)], state.path())
        });
        GATE.wait();
        let new = Catalog::new(old.root.clone(), Default::default());
        // Probe while the old receipt exists but the XML has not committed.
        let fenced = matches!(
            new.ownership().unwrap().writer.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        );
        let busy = matches!(new.metadata_lease(), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        let writer = new.clone();
        let target = game.clone();
        let activity = scope.spawn(move || writer.set_favorite(&target, true));
        GATE.wait();
        pending.join().unwrap().unwrap();
        assert!(fenced, "a second writer can race the staged XML");
        assert!(busy);
        let _lease = new.metadata_lease().unwrap();
        let saved = activity.join().unwrap().unwrap();
        assert!(saved.is_favorite());
        assert_eq!(saved.name, "New & improved");
        assert_eq!(need(&new, &saved, state.path()), Artwork(REMOTE.into()));
    });
}
