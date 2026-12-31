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
