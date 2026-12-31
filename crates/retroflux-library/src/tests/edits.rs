use super::*;
use std::time::Duration;

mod batch;
mod enrichment;
mod publication;

fn first(catalog: &Catalog) -> Game {
    catalog.games(&["*"]).next().unwrap().unwrap()
}

#[test]
fn iteration_yields_browsable_games_and_defers_later_systems() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &["gb/Set/First.gb", "gb/Other.gb", "snes/Last.sfc"],
    );
    let mut games = catalog.games(&["*"]);
    gamelist(
        home.path(),
        "<game><path>./Set/First.gb</path><name>New title</name><favorite>true</favorite></game><game><path>./Other.gb</path><hidden>true</hidden></game>",
    );
    let game = games.next().unwrap().unwrap();
    assert_eq!(game.name, "New title");
    assert!(game.is_favorite());
    assert_eq!(game.play_count(), 0);
    assert!(game.last_played().is_none());
    let dir = catalog.data.join("gamelists/snes");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("gamelist.xml"), "<bad>").unwrap();
    assert_eq!(
        games.next().unwrap().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(games.next().is_none());
}

#[test]
fn cloned_catalogs_apply_changes_to_current_values_not_the_launch_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set/A & B.gb", "gb/B.gb"]);
    let reader = catalog.clone();
    let original = first(&catalog);
    assert_eq!(original.name, "A & B");
    assert!(!catalog.data.exists());
    let when = SystemTime::now();
    let favorite = catalog.set_favorite(&original, true).unwrap();
    assert!(favorite.is_favorite());
    assert!(!original.is_favorite());
    assert_eq!(first(&reader), favorite);
    catalog.record_play(&original, when).unwrap();
    reader.record_play(&original, when).unwrap();
    let saved = catalog
        .finish_play(&original, when, Duration::from_millis(12_300))
        .unwrap();
    assert_eq!(saved.play_count(), 2);
    assert_eq!(saved.play_time(), Duration::from_secs(12));
    assert!(saved.last_played().is_some());
    assert_eq!(
        reader.favorites(&["*"]).unwrap(),
        std::slice::from_ref(&saved)
    );
    let root = catalog.read_root(&["*"]).unwrap();
    let children = reader.read_folder(folder(&root[0]), &["*"]).unwrap();
    assert_eq!(
        folder(&children[0]).metadata.get("lastplayed"),
        saved.metadata.get("lastplayed")
    );
    let removed = catalog.set_favorite(&original, false).unwrap();
    assert_eq!(removed.play_count(), 2);
    assert!(!removed.is_favorite());
    let fresh = Catalog::new(catalog.root.clone(), Default::default());
    assert_eq!(first(&fresh), removed);
    assert_eq!(fresh.recent_report(&["*"], 24).unwrap().games, [removed]);
}

#[test]
fn simultaneous_clones_count_each_play_once_from_the_same_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let when = SystemTime::now();
    let start = std::sync::Barrier::new(6);
    let mut counts = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..6)
            .map(|_| {
                let writer = catalog.clone();
                let (start, game) = (&start, &game);
                scope.spawn(move || {
                    start.wait();
                    writer.record_play(game, when).unwrap().play_count()
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    counts.sort_unstable();
    assert_eq!(counts, [1, 2, 3, 4, 5, 6]);
    assert_eq!(game.play_count(), 0);
    assert_eq!(first(&catalog).play_count(), 6);
    assert_eq!(
        first(&Catalog::new(catalog.root, Default::default())).play_count(),
        6
    );
}

#[test]
fn subsecond_finish_updates_both_timestamps_but_overflow_updates_neither() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set/A.gb"]);
    gamelist(
        home.path(),
        "<game><path>./Set/A.gb</path><playcount>4</playcount>\
        <playtime>18446744073709551615</playtime></game>",
    );
    let game = first(&catalog);
    let now = SystemTime::now();
    let saved = catalog
        .commit(&game, Change::Finished(now, Duration::from_millis(999)))
        .unwrap();
    assert_eq!(saved.game.play_count(), 4);
    assert_eq!(saved.game.play_time().as_secs(), u64::MAX);
    assert!(saved.game.last_played().is_some());
    assert_eq!(
        saved.parent.unwrap().metadata.get("lastplayed"),
        saved.game.metadata.get("lastplayed")
    );
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let before = fs::read(&path).unwrap();
    let second = Duration::from_secs(1);
    let error = catalog
        .finish_play(&game, now + second, second)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(path).unwrap(), before);
    assert_eq!(first(&catalog), saved.game);
}

#[test]
fn invalid_times_and_disappearing_roms_never_create_a_gamelist() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let epoch = SystemTime::UNIX_EPOCH;
    for when in [
        epoch.checked_sub(Duration::from_secs(1)),
        epoch.checked_add(Duration::from_secs(253_402_300_800)),
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(
            catalog.record_play(&game, when).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    fs::remove_file(&game.path).unwrap();
    assert_eq!(
        catalog.set_favorite(&game, true).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!catalog.data.exists());
}

#[test]
fn updating_existing_metadata_preserves_user_edits_and_unmounted_entries() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let stale = "<game><path>./Missing.gb</path><rating>0.83</rating></game>";
    gamelist(
        home.path(),
        &format!(
            "<game><path>./A.gb</path><name>Updated</name><playcount>15</playcount><playtime>53</playtime><ext a='1'/></game>{stale}"
        ),
    );
    let when = SystemTime::now();
    let started = catalog.record_play(&game, when).unwrap();
    assert_eq!(started.name, "Updated");
    assert_eq!(started.play_count(), 16);
    let ended = catalog
        .finish_play(&game, when, Duration::from_secs(3))
        .unwrap();
    assert_eq!(ended.play_time(), Duration::from_secs(56));
    let saved = fs::read_to_string(catalog.data.join("gamelists/gb/gamelist.xml")).unwrap();
    assert!(saved.contains(stale) && saved.contains("<ext a='1'/>"));
}

#[test]
fn saves_use_disk_counters_and_do_not_stamp_stale_neighbors_as_current() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "gb/B.gb"]);
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let xml = "<game><playcount>1</playcount><playtime>2</playtime><path>./A.gb</path></game>\
        <game><path>./B.gb</path><name>Old</name></game>";
    gamelist(home.path(), xml);
    let game = first(&catalog);
    assert_eq!(game.play_count(), 1);
    // Simulate another edit within a coarse filesystem timestamp tick.
    let replace = |from: &str, to: &str| {
        let old = path.metadata().unwrap();
        let xml = fs::read_to_string(&path).unwrap();
        fs::write(&path, xml.replace(from, to)).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        assert_eq!(old.len(), file.metadata().unwrap().len());
        file.set_modified(old.modified().unwrap()).unwrap();
    };
    replace(">1<", ">8<");
    replace("Old", "New");
    let now = SystemTime::now();
    assert_eq!(catalog.record_play(&game, now).unwrap().play_count(), 9);
    let mut games = catalog.games(&["*"]);
    assert_eq!(games.next().unwrap().unwrap().play_count(), 9);
    assert_eq!(games.next().unwrap().unwrap().name, "New");
    replace(">2<", ">7<");
    let saved = catalog
        .finish_play(&game, now, Duration::from_secs(3))
        .unwrap();
    assert_eq!(saved.play_time(), Duration::from_secs(10));
    assert_eq!(first(&catalog), saved);
}

#[test]
fn ambiguous_physical_systems_cannot_edit_the_same_gamelist() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["GB/A.gb"]);
    let game = first(&catalog);
    catalog.set_favorite(&game, true).unwrap();
    if catalog.root.join("gb").exists() {
        return; // Case-insensitive filesystem; only one physical system.
    }
    files(&catalog.root, &["gb/A.gb"]);
    let path = catalog.data.join("gamelists/gb/gamelist.xml");
    let before = fs::read(&path).unwrap();
    for game in catalog.games(&["*"]) {
        assert!(
            catalog
                .record_play(&game.unwrap(), SystemTime::now())
                .is_err()
        );
    }
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn failed_updates_never_replace_unreadable_or_ambiguous_metadata() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    for content in [
        "<broken>",
        "<game><path>./A.gb</path><playcount>oops</playcount></game>",
        "<game><path>./A.gb</path><playcount>18446744073709551615</playcount></game>",
        "<game><path>./A.gb</path></game><game><path>A.gb</path></game>",
    ] {
        gamelist(home.path(), content);
        let path = catalog.data.join("gamelists/gb/gamelist.xml");
        let before = fs::read(&path).unwrap();
        assert!(catalog.record_play(&game, SystemTime::now()).is_err());
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn writes_reject_foreign_systems_and_rom_directories() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let mut game = first(&catalog);
    Arc::make_mut(&mut game.system).id = "../other".into();
    assert!(catalog.set_favorite(&game, true).is_err());
    let mut nested = catalog.clone();
    nested.data = catalog.root.join("gb/ES-DE");
    assert!(nested.set_favorite(&first(&nested), true).is_err());
    assert!(!nested.data.exists());
}

#[cfg(unix)]
#[test]
fn saves_refuse_symlinked_parents_and_files() {
    use std::os::unix::fs::symlink;
    for dest in ["gamelists", "gamelists/gb", "gamelists/gb/gamelist.xml"] {
        let home = tempfile::tempdir().unwrap();
        let catalog = library(home.path(), &["gb/A.gb"]);
        let game = first(&catalog);
        let link = catalog.data.join(dest);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let outside = home.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, &link).unwrap();
        assert!(catalog.set_favorite(&game, true).is_err());
        assert!(link.is_symlink());
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }
}
