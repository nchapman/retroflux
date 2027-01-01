//! Exercise real temporary files, replacement, cleanup and restart. The probes
//! only decide when to damage a file or stop the isolated test process.
use super::*;
use crate::edits::SavePoint;
use std::{env, process};

const LIST: &str = "ES-DE/gamelists/gb/gamelist.xml";
const ORIGINAL: &str = "<game><path>./Set/A.gb</path><playcount>7</playcount></game>\
    <game><path>./B.gb</path><name>Other</name></game>";

#[test]
fn large_saves_do_not_issue_a_synchronous_write_per_parser_chunk() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let description = "D".repeat(512 * 1024);
    gamelist(
        home.path(),
        &format!("<game><path>./A.gb</path><desc>{description}</desc></game>"),
    );
    let writes = || crate::edits::STAGE_WRITES.with(|count| count.get());
    let before = writes();
    let saved = catalog.set_favorite(&first(&catalog), true).unwrap();
    assert!(
        writes() - before <= 5,
        "{} writes for a half-MiB list",
        writes() - before
    );
    assert!(saved.is_favorite());
    assert_eq!(
        first(&catalog).metadata.description(),
        Some(description.as_str())
    );
}

#[test]
fn damaged_replacements_never_publish_or_leak_into_the_cache() {
    let faults: [fn(SavePoint<'_>); 3] = [
        |point| {
            if let SavePoint::Written(temp) = point {
                fs::write(temp, "<gameList><game>").unwrap();
            }
        },
        |point| replace_in_stage(point, ">8<", ">9<"),
        // Still well-formed, same length, requested change intact.
        |point| replace_in_stage(point, "Other", "OtHer"),
    ];
    for damage in faults {
        let home = tempfile::tempdir().unwrap();
        let mut catalog = library(home.path(), &["gb/Set/A.gb", "gb/B.gb"]);
        gamelist(home.path(), ORIGINAL);
        let game = first(&catalog);
        let path = home.path().join(LIST);
        let before = fs::read(&path).unwrap();
        catalog.on_save = damage;
        let error = catalog.record_play(&game, SystemTime::now()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        assert_eq!(first(&catalog), game);
    }
}

fn replace_in_stage(point: SavePoint<'_>, from: &str, to: &str) {
    if let SavePoint::Written(temp) = point {
        let xml = fs::read_to_string(temp).unwrap();
        assert!(xml.contains(from));
        fs::write(temp, xml.replace(from, to)).unwrap();
    }
}

#[test]
fn destination_created_or_changed_before_publication_wins() {
    for existing in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let mut catalog = library(home.path(), &["gb/Set/A.gb"]);
        if existing {
            gamelist(home.path(), ORIGINAL);
        }
        let game = first(&catalog);
        const OTHER: &str =
            "<gameList><game><path>./Set/A.gb</path><playcount>55</playcount></game></gameList>";
        catalog.on_save = |point| {
            if let SavePoint::Verified(temp) = point {
                fs::write(temp.with_file_name("gamelist.xml"), OTHER).unwrap();
            }
        };
        assert!(catalog.record_play(&game, SystemTime::now()).is_err());
        let path = home.path().join(LIST);
        assert_eq!(fs::read_to_string(&path).unwrap(), OTHER);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        assert_eq!(first(&catalog).play_count(), 55);
    }
}

#[cfg(unix)]
#[test]
fn read_only_gamelists_are_not_bypassed_and_replacement_preserves_mode() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set/A.gb"]);
    gamelist(home.path(), ORIGINAL);
    let path = home.path().join(LIST);
    let before = fs::read(&path).unwrap();
    let game = first(&catalog);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let error = catalog.set_favorite(&game, true).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    catalog.set_favorite(&game, true).unwrap();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
}

#[test]
fn failed_rename_leaves_the_previous_file_and_a_retry_counts_once() {
    let home = tempfile::tempdir().unwrap();
    let mut catalog = library(home.path(), &["gb/Set/A.gb"]);
    gamelist(home.path(), ORIGINAL);
    let game = first(&catalog);
    let path = home.path().join(LIST);
    let before = fs::read(&path).unwrap();
    catalog.on_save = |point| {
        if let SavePoint::Verified(temp) = point {
            fs::remove_file(temp).unwrap();
        }
    };
    assert!(catalog.record_play(&game, SystemTime::now()).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
    assert_eq!(first(&catalog), game);
    catalog.on_save = |_| {};
    let saved = catalog.record_play(&game, SystemTime::now()).unwrap();
    assert_eq!(saved.play_count(), 8);
    assert_eq!(
        first(&Catalog::new(catalog.root, Default::default())),
        saved
    );
}

#[test]
fn synchronous_play_is_committed_even_if_the_file_goes_offline_after_rename() {
    let home = tempfile::tempdir().unwrap();
    let mut catalog = library(home.path(), &["gb/Set/A.gb"]);
    let game = first(&catalog);
    catalog.on_save = |point| {
        if let SavePoint::Replaced(path) = point {
            fs::rename(path, path.with_extension("offline")).unwrap();
        }
    };
    let saved = catalog.record_play(&game, SystemTime::now()).unwrap();
    assert_eq!(saved.play_count(), 1);
    let path = home.path().join(LIST);
    fs::rename(path.with_extension("offline"), &path).unwrap();
    assert_eq!(first(&catalog), saved);
    assert_eq!(
        first(&Catalog::new(catalog.root, Default::default())),
        saved
    );
}

#[test]
fn activity_replaces_noncanonical_imported_flags_and_timestamps() {
    for persistent in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut catalog = library(home.path(), &["gb/Set/A.gb"]);
        gamelist(
            home.path(),
            "<game><path>./Set/A.gb</path><favorite>1</favorite><lastplayed>unknown</lastplayed></game>\
            <folder><path>./Set</path><lastplayed>never</lastplayed></folder>",
        );
        if persistent {
            catalog =
                Catalog::open_working(catalog.root, Default::default(), state.path()).unwrap();
        }
        let game = first(&catalog);
        assert!(catalog.set_favorite(&game, true).unwrap().is_favorite());
        let saved = catalog.record_play(&game, SystemTime::now()).unwrap();
        catalog.flush_working().unwrap();
        drop(catalog);
        let imported = first(&library(home.path(), &[]));
        assert!(imported.is_favorite());
        assert_eq!(imported.play_count(), 1);
        assert!(imported.last_played().is_some());
        assert_eq!(imported.last_played(), saved.last_played());
    }
}

#[test]
fn restart_after_interrupted_save() {
    const PHASE: &str = "RETROFLUX_TEST_GAMELIST_INTERRUPTION";
    const INTERRUPTED: i32 = 76;
    if let Ok(phase) = env::var(PHASE) {
        let mut catalog =
            Catalog::new(env::current_dir().unwrap().join("ROMs"), Default::default());
        catalog.on_save = match phase.as_str() {
            "before" => |point| {
                if matches!(point, SavePoint::Verified(_)) {
                    process::exit(INTERRUPTED); // Skip temporary file cleanup.
                }
            },
            "after" => |point| {
                if matches!(point, SavePoint::Replaced(_)) {
                    process::exit(INTERRUPTED);
                }
            },
            _ => panic!("unexpected interruption phase"),
        };
        catalog
            .record_play(&first(&catalog), SystemTime::now())
            .unwrap();
        panic!("did not interrupt {phase} rename");
    }

    for existing in [false, true] {
        for phase in ["before", "after"] {
            let home = tempfile::tempdir().unwrap();
            let catalog = library(home.path(), &["gb/Set/A.gb"]);
            if existing {
                gamelist(home.path(), ORIGINAL);
            }
            let path = home.path().join(LIST);
            let before = existing.then(|| fs::read(&path).unwrap());
            let output = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::edits::publication::restart_after_interrupted_save",
                ])
                .current_dir(home.path())
                .env(PHASE, phase)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(INTERRUPTED), "{output:?}");
            if phase == "before" {
                if let Some(old) = before {
                    assert_eq!(fs::read(&path).unwrap(), old);
                } else {
                    assert!(!path.try_exists().unwrap());
                }
            }
            let reopened = Catalog::new(catalog.root, Default::default());
            let game = first(&reopened);
            let count = if existing { 7 } else { 0 } + u64::from(phase == "after");
            assert_eq!(game.play_count(), count);
            assert_eq!(game.last_played().is_some(), phase == "after");
            let root = reopened.read_root(&["*"]).unwrap();
            let children = reopened.read_folder(folder(&root[0]), &["*"]).unwrap();
            assert_eq!(
                folder(&children[0]).metadata.get("lastplayed"),
                game.metadata.get("lastplayed")
            );
            // An orphaned stage must never be mistaken for an extra play.
            let next = reopened.record_play(&game, SystemTime::now()).unwrap();
            assert_eq!(next.play_count(), count + 1);
        }
    }
}

#[test]
fn reopened_catalog_observes_same_stamp_publications() {
    let home = tempfile::tempdir().unwrap();
    let old = library(home.path(), &["gb/A.gb"]);
    let when = SystemTime::now();
    let game = old.record_play(&first(&old), when).unwrap();
    let new = Catalog::new(old.root.clone(), Default::default());
    assert_eq!(first(&new).play_count(), 1);
    let path = home.path().join(LIST);
    let before = path.metadata().unwrap();
    old.record_play(&game, when).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    assert_eq!(before.len(), file.metadata().unwrap().len());
    file.set_modified(before.modified().unwrap()).unwrap();
    assert_eq!(first(&new).play_count(), 2);
}

#[test]
fn independent_data_trees_do_not_block_each_others_catalog_reads() {
    let home = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let a = library(home.path(), &["gb/A.gb"]);
    let b = library(other.path(), &["gb/B.gb"]);
    let _edit = a.lock_writer().unwrap();
    let independent = b.ownership().unwrap().writer.try_lock().is_ok();
    drop(_edit);
    assert!(independent);
}

#[test]
fn metadata_lease_fences_reopen_but_not_activity_or_other_libraries() {
    let home = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let old = library(home.path(), &["gb/A.gb"]);
    let catalog = Catalog::new(old.root.canonicalize().unwrap(), Default::default());
    let lease = old.metadata_lease().unwrap();
    assert!(!old.data.exists());
    let _independent = library(other.path(), &["gb/B.gb"])
        .metadata_lease()
        .unwrap();
    let busy = |c: &Catalog| {
        assert!(matches!(c.metadata_lease(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    };
    busy(&old.clone());
    busy(&catalog);
    drop(old);
    catalog.set_favorite(&first(&catalog), true).unwrap();
    let reopened = Catalog::new(catalog.root.clone(), Default::default());
    busy(&reopened);
    drop(lease);
    let _next = reopened.metadata_lease().unwrap();
    busy(&catalog);
}

#[test]
fn metadata_lease_refreshes_a_reused_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let lease = catalog.metadata_lease().unwrap();
    let path = home.path().join(LIST);
    // Use an equal-length edit between sessions on a coarse timestamp volume.
    let old = "<game><path>./A.gb</path><name>Old</name></game>";
    gamelist(home.path(), old);
    let stamp = path.metadata().unwrap().modified().unwrap();
    assert_eq!(first(&catalog).name, "Old");
    drop(lease);
    gamelist(home.path(), &old.replace("Old", "New"));
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let _next = catalog.metadata_lease().unwrap();
    assert_eq!(first(&catalog).name, "New");
}

#[cfg(unix)]
#[test]
fn metadata_lease_resolves_aliases_before_the_data_tree_exists() {
    let home = tempfile::tempdir().unwrap();
    let original = library(home.path(), &["gb/A.gb"]);
    let alias = home.path().join("alias");
    std::os::unix::fs::symlink(home.path(), &alias).unwrap();
    let reopened = Catalog::new(alias.join("ROMs"), Default::default());
    let _lease = original.metadata_lease().unwrap();
    assert_eq!(
        reopened.metadata_lease().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!original.data.exists());
}
