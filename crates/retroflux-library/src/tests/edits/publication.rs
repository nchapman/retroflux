//! Exercise real temporary files, replacement, cleanup and restart. The probes
//! only decide when to damage a file or stop the isolated test process.
use super::*;
use crate::edits::SavePoint;
use std::{env, process};

const LIST: &str = "ES-DE/gamelists/gb/gamelist.xml";
const ORIGINAL: &str = "<game><path>./Set/A.gb</path><playcount>7</playcount></game>\
    <game><path>./B.gb</path><name>Other</name></game>";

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
                if matches!(point, SavePoint::Replaced) {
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
