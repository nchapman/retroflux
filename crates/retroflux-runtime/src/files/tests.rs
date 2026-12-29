use std::io::{Cursor, Read, Seek, SeekFrom};

use super::*;

fn id(bytes: &[u8]) -> ContentId {
    ContentId::new(Some(Cursor::new(bytes))).unwrap()
}

/// Start and end a session, returning whether the game may use these files.
fn play(files: &GameFiles, content: ContentId, adopt: bool) -> bool {
    let claim = files.claim(content, adopt).unwrap();
    claim.is_some_and(|mut claim| claim.commit().is_ok())
}

/// Every file below a folder, relative to it.
fn files(root: &Path) -> Vec<String> {
    fn visit(root: &Path, folder: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, found);
            } else {
                found.push(path.strip_prefix(root).unwrap().to_str().unwrap().into());
            }
        }
    }
    let mut found = Vec::new();
    visit(root, root, &mut found);
    found.sort();
    found
}

#[test]
fn a_player_sees_only_named_saves_grouped_by_system_and_emulator() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let name = Path::new("Homebrew/Moon Garden v1.1");
    let game = folders.game(Some("gb"), name, "retroflux_gb").unwrap();
    let mut claim = game.claim(id(b"rom"), false).unwrap().unwrap();
    claim.commit().unwrap();
    let mut ram = game.ram(1).unwrap();
    for byte in [1, 2] {
        ram.autosave(|bytes| {
            bytes[0] = byte;
            io::Result::Ok(())
        })
        .unwrap();
    }
    let states = game.states("Core", id(b"rom")).unwrap();
    for slot in [0, 9, StateSlots::RESUME] {
        states.save(slot, b"state").unwrap();
    }
    assert_eq!(
        files(&folders.saves),
        [
            "gb/Homebrew/Moon Garden v1.1.srm",
            "gb/Homebrew/Moon Garden v1.1.srm.prev",
        ]
    );
    assert_eq!(
        files(&folders.states),
        [
            "gb/retroflux_gb/Homebrew/Moon Garden v1.1.state",
            "gb/retroflux_gb/Homebrew/Moon Garden v1.1.state.auto",
            "gb/retroflux_gb/Homebrew/Moon Garden v1.1.state9",
        ]
    );
    // Another emulator continues the battery save but keeps its own states.
    drop(ram);
    let other = folders.game(Some("gb"), name, "gambatte").unwrap();
    assert!(other.ram(1).unwrap().has_snapshot());
    let other = other.states("Core", id(b"rom")).unwrap();
    assert_eq!(other.load(0).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn each_emulator_keeps_its_own_clock_format() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let game = |emulator| {
        folders
            .game(Some("gb"), Path::new("Clock"), emulator)
            .unwrap()
    };
    let (first, second) = (game("one"), game("two"));
    let save = |files: &GameFiles, data: &'static [u8]| {
        let mut clock = files.rtc(data.len()).unwrap();
        clock
            .autosave(|bytes| {
                bytes.copy_from_slice(data);
                io::Result::Ok(())
            })
            .unwrap();
    };
    save(&first, b"8 bytes!");
    save(&second, b"longer clock");
    assert!(first.rtc(8).unwrap().has_snapshot());
    // A clock alone still belongs to its game.
    assert!(play(&first, id(b"first"), true));
    assert!(!play(&second, id(b"second"), false));
}

#[test]
fn battery_identity_follows_contents_not_times_or_other_emulators() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let files = folders.game(Some("gb"), Path::new("Game"), "one").unwrap();
    let write = |path: &Path, bytes: &[u8]| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    };
    let id = || files.battery_id().unwrap();
    let mut seen = vec![id()];
    let ram = files.ram_path();
    for (path, bytes) in [
        (ram.clone(), &b""[..]),
        (ram.clone(), b"a"),
        // Cores such as bsnes write their own clock beside the battery save.
        (ram.with_extension("rtc"), b"a"),
        (folders.states.join("gb/one/Game.rtc"), b"a"),
    ] {
        write(&path, bytes);
        assert!(!seen.contains(&id()), "{}", path.display());
        seen.push(id());
    }
    write(&folders.states.join("gb/two/Game.rtc"), b"other");
    write(&ram, b"a");
    assert_eq!(seen.last(), Some(&id()));
}

#[test]
fn an_inserted_disc_is_remembered_privately() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let game = folders.game(Some("psx"), Path::new("Game"), "one").unwrap();
    assert_eq!(game.disc(), None);
    for path in ["", "/roms/Disc 2.chd"] {
        let disc = Disc {
            index: 1,
            path: path.into(),
        };
        game.save_disc(&disc).unwrap();
        assert_eq!(game.disc(), Some(disc));
    }
    assert!(!folders.saves.exists() && !folders.states.exists());
}

#[test]
fn saves_belong_to_one_game_until_the_player_hands_them_over() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let game = |emulator| {
        folders
            .game(Some("gb"), Path::new("Tetris"), emulator)
            .unwrap()
    };
    let (first, second) = (id(b"first"), id(b"second"));
    let files = game("one");
    // Playing without saving leaves nothing to protect.
    assert!(play(&files, first, false));
    assert!(play(&files, second, false));
    // Either a battery save or any emulator's state is worth protecting.
    let save = folders.saves.join("gb/Tetris.srm");
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    fs::write(&save, [1]).unwrap();
    assert!(!play(&files, first, false));
    fs::remove_file(&save).unwrap();
    let states = files.states("One", second).unwrap();
    states.save(StateSlots::RESUME, b"state").unwrap();
    assert!(!play(&game("two"), first, false));
    assert!(play(&files, second, false), "still the owner");

    assert!(play(&files, first, true));
    assert!(play(&files, first, false));
    assert!(!play(&files, second, false));
}

#[test]
fn a_save_without_a_known_owner_goes_to_the_first_game() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    fs::create_dir_all(folders.saves.join("gb")).unwrap();
    fs::write(folders.saves.join("gb/Tetris.srm"), [7]).unwrap();
    let files = folders
        .game(Some("gb"), Path::new("Tetris"), "core")
        .unwrap();
    assert!(play(&files, id(b"rom"), false));
    assert!(!play(&files, id(b"other"), false));
}

#[test]
fn a_damaged_record_still_protects_the_saves() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let files = folders
        .game(Some("gb"), Path::new("Tetris"), "core")
        .unwrap();
    assert!(play(&files, id(b"rom"), false));
    let record = folders.private.join("saves/gb/Tetris.game");
    for damage in [&b""[..], b"12"] {
        fs::write(&record, damage).unwrap();
        assert!(play(&files, id(b"other"), false), "nothing to protect");
        fs::create_dir_all(folders.saves.join("gb")).unwrap();
        fs::write(files.ram_path(), [7]).unwrap();
        fs::write(&record, damage).unwrap();
        assert!(!play(&files, id(b"rom"), false));
        assert!(play(&files, id(b"rom"), true));
        assert!(play(&files, id(b"rom"), false));
        fs::remove_file(files.ram_path()).unwrap();
    }
}

#[test]
fn a_running_game_keeps_its_name_before_its_first_save() {
    let root = tempfile::tempdir().unwrap();
    let files = SaveFolders::within(root.path())
        .game(Some("gb"), Path::new("Tetris"), "core")
        .unwrap();
    let mut running = files.claim(id(b"first"), false).unwrap().unwrap();
    running.commit().unwrap();
    for adopt in [false, true] {
        let error = files.claim(id(b"second"), adopt).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WouldBlock);
    }
    files
        .ram(1)
        .unwrap()
        .autosave(|_| io::Result::Ok(()))
        .unwrap();
    drop(running);
    assert!(!play(&files, id(b"second"), false));
    assert!(play(&files, id(b"first"), false));
}

#[test]
fn an_abandoned_claim_leaves_the_owner_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let files = SaveFolders::within(root.path())
        .game(Some("gb"), Path::new("Tetris"), "core")
        .unwrap();
    assert!(play(&files, id(b"first"), false));
    fs::create_dir_all(files.ram_path().parent().unwrap()).unwrap();
    fs::write(files.ram_path(), [1]).unwrap();
    // The second game can't use a save of this size, so its launch fails.
    let claim = files.claim(id(b"second"), true).unwrap().unwrap();
    assert!(files.ram(2).is_err());
    drop(claim);
    assert!(play(&files, id(b"first"), false));
    assert!(!play(&files, id(b"second"), false));
}

#[test]
fn names_cannot_leave_the_folders_or_exceed_the_file_name_limit() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let longest = "a".repeat(NAME_LIMIT - LONGEST_SUFFIX);
    for name in [&longest, "Zelda: DX", "a\\b"] {
        if cfg!(windows) && name != longest {
            continue;
        }
        let files = folders.game(None, Path::new(name), "core").unwrap();
        assert!(play(&files, id(b"rom"), false));
        let mut ram = files.ram(1).unwrap();
        for byte in [1, 2] {
            ram.autosave(|bytes| {
                bytes[0] = byte;
                io::Result::Ok(())
            })
            .unwrap();
        }
        let states = files.states("Core", id(b"rom")).unwrap();
        for slot in [0, 1, 9, StateSlots::RESUME] {
            states.save(slot, b"state").unwrap();
        }
    }
    for (system, name, emulator) in [
        (None, "", "core"),
        (None, "../Game", "core"),
        (None, "/Game", "core"),
        (None, "a/../Game", "core"),
        (Some(""), "Game", "core"),
        (Some(".."), "Game", "core"),
        (Some("a/b"), "Game", "core"),
        (None, "Game", ""),
        (None, "Game", ".."),
        (None, "Game", "a/b"),
        (None, &format!("{longest}a"), "core"),
    ] {
        assert!(
            folders.game(system, Path::new(name), emulator).is_err(),
            "{system:?} {name} {emulator}"
        );
    }
}

#[test]
fn no_content_is_not_an_empty_game() {
    assert_ne!(ContentId::new(None::<fs::File>).unwrap(), id(b""));
}

/// A synthetic image with a header and one marked byte. Count bytes read.
#[derive(Clone)]
struct Image {
    header: [u8; 124],
    size: u64,
    marked: u64,
    position: u64,
    read: u64,
}

impl Image {
    fn new(size: u64, marked: u64) -> Self {
        Self {
            header: [0; 124],
            size,
            marked,
            position: 0,
            read: 0,
        }
    }
}

impl Read for Image {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let len = (self.size - self.position).min(buffer.len() as u64);
        let buffer = &mut buffer[..len as usize];
        buffer.fill(0);
        if let Some(header) = self.header.get(self.position as usize..) {
            let n = header.len().min(buffer.len());
            buffer[..n].copy_from_slice(&header[..n]);
        }
        if (self.position..self.position + len).contains(&self.marked) {
            buffer[(self.marked - self.position) as usize] = 1;
        }
        self.position += len;
        self.read += len;
        Ok(buffer.len())
    }
}

impl Seek for Image {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.position = match to {
            SeekFrom::Start(at) => at,
            SeekFrom::End(by) => self.size.checked_add_signed(by).unwrap(),
            SeekFrom::Current(by) => self.position.checked_add_signed(by).unwrap(),
        };
        Ok(self.position)
    }
}

const MIB: u64 = 1024 * 1024;

#[test]
fn a_disc_is_identified_without_reading_it_all() {
    let mut disc = Image::new(700 * MIB, 0);
    ContentId::new(Some(&mut disc)).unwrap();
    assert!(disc.read <= 4 * MIB, "read {} bytes", disc.read);
}

#[test]
fn discs_differ_by_size_header_and_end() {
    let size = 700 * MIB;
    let id = |size, marked| ContentId::new(Some(Image::new(size, marked))).unwrap();
    let disc = id(size, 84);
    assert_eq!(disc, id(size, 84));
    for other in [id(size, 85), id(size, size - 1), id(size + 1, 84)] {
        assert_ne!(disc, other);
    }
}

#[test]
fn every_byte_of_a_cartridge_counts() {
    // The largest GBA cartridge. A translation can change a few bytes anywhere.
    let id = |marked| ContentId::new(Some(Image::new(32 * MIB, marked))).unwrap();
    assert_ne!(id(20 * MIB + 12_345), id(20 * MIB + 12_346));
}

#[test]
fn checking_storage_leaves_nothing_in_the_players_folders() {
    let dir = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(dir.path());
    folders.check().unwrap();
    assert_eq!(folders.saves.read_dir().unwrap().count(), 0);
    folders.check().unwrap();
    // Something else in the way, as when a card's file system is damaged.
    fs::remove_dir(&folders.saves).unwrap();
    fs::write(&folders.saves, []).unwrap();
    assert!(folders.check().is_err());
}

fn chd(size: u64, digest: u8) -> Image {
    let mut image = Image::new(size, size - 1);
    image.header[..8].copy_from_slice(b"MComprHD");
    image.header[8..12].copy_from_slice(&124u32.to_be_bytes());
    image.header[12..16].copy_from_slice(&5u32.to_be_bytes());
    image.header[84..104].fill(digest);
    image
}

#[test]
fn chd_identity_reads_only_the_v5_header_and_follows_the_combined_digest() {
    let mut disc = chd(700 * MIB, 1);
    let first = ContentId::new(Some(&mut disc)).unwrap();
    assert_eq!(disc.read, 124);
    assert_eq!(first, ContentId::new(Some(chd(MIB, 1))).unwrap());
    assert_ne!(first, ContentId::new(Some(chd(MIB, 2))).unwrap());
}

#[test]
fn invalid_chd_headers_fall_back_without_rereading_the_prefix() {
    for field in [0..8, 8..12, 12..16, 84..104] {
        let mut image = chd(MIB, 1);
        image.header[field].fill(0);
        let mut original = image.clone();
        let mut hash = Hasher::new();
        hash.update(&[1]).update_reader(&mut original).unwrap();
        assert_eq!(
            ContentId::new(Some(&mut image)).unwrap().current,
            hash.finalize()
        );
        assert_eq!(image.read, MIB);
    }
}

#[test]
fn a_disc_keeps_named_battery_clock_and_states_across_identity_changes() {
    for (image, sampled) in [
        (chd(33 * MIB, 1), false),
        (chd(33 * MIB, 1), true),
        (Image::new(33 * MIB, 0), false),
        (Image::new(33 * MIB, 0), true),
        (chd(MIB, 1), false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let folders = SaveFolders::within(root.path());
        let files = folders.game(None, Path::new("Disc"), "one").unwrap();
        let mut hash = Hasher::new();
        if sampled {
            hash.update(&[3]).update(&image.size.to_le_bytes());
            let mut reader = image.clone();
            for i in 0..64 {
                let end = image.size - 65536;
                reader.position = if i == 63 { end } else { end / 63 * i };
                hash.update_reader((&mut reader).take(65536)).unwrap();
            }
        } else {
            hash.update(&[1]).update_reader(image.clone()).unwrap();
        }
        let old = hash.finalize();
        let record = folders.private.join("saves/Disc.game");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, old.to_hex().as_bytes()).unwrap();
        for mut file in [files.ram(1).unwrap(), files.rtc(1).unwrap()] {
            file.autosave(|bytes| {
                bytes[0] = 7;
                io::Result::Ok(())
            })
            .unwrap();
        }
        let slots = files.states("Core", ContentId::single(old)).unwrap();
        let battery = files.battery_id().unwrap();
        slots.save_resume(b"resume", battery).unwrap();
        slots.save_with_preview(1, b"manual", b"preview").unwrap();
        let first = if sampled { 4 * MIB } else { image.size };
        let warm = if image.header[84] != 0 { 124 } else { 4 * MIB };
        // Abandon the first launch, commit the second, then restart.
        for (commit, limit) in [(false, first), (true, first), (true, warm)] {
            let mut reader = image.clone();
            let content = files.identify(Some(&mut reader)).unwrap();
            let mut claim = files.claim(content, false).unwrap().expect("same game");
            assert_eq!(reader.read, limit);
            assert!(files.ram(1).unwrap().has_snapshot());
            assert!(files.rtc(1).unwrap().has_snapshot());
            let states = files.states("Core", content).unwrap();
            assert_eq!(states.preview(1).unwrap().unwrap(), b"preview");
            assert_eq!(states.load(1).unwrap(), b"manual");
            assert_eq!(states.resume(battery).unwrap().unwrap(), b"resume");
            assert!(files.states("Other", content).unwrap().load(1).is_err());
            if commit {
                claim.commit().unwrap();
            } else {
                assert_eq!(fs::read(&record).unwrap(), old.to_hex().as_bytes());
            }
        }
        let mut replacement = chd(image.size, 2);
        let other = files.identify(Some(&mut replacement)).unwrap();
        assert_eq!(replacement.read, 124);
        assert!(files.claim(other, false).unwrap().is_none());
        assert!(files.states("Core", other).unwrap().load(1).is_err());
    }
}

#[test]
fn a_stale_owner_without_progress_does_not_force_a_full_disc_read() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let files = folders.game(None, Path::new("Disc"), "one").unwrap();
    let record = folders.private.join("saves/Disc.game");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, id(b"another game").current.to_hex().as_bytes()).unwrap();
    let mut reader = chd(33 * MIB, 1);
    let content = files.identify(Some(&mut reader)).unwrap();
    assert_eq!(reader.read, 124);
    assert!(play(&files, content, false));
}

#[test]
fn a_copied_state_without_its_record_still_checks_the_disc() {
    let root = tempfile::tempdir().unwrap();
    let folders = SaveFolders::within(root.path());
    let files = folders.game(None, Path::new("Disc"), "one").unwrap();
    let mut hash = Hasher::new();
    hash.update(&[1]).update_reader(chd(MIB, 1)).unwrap();
    let slots = files
        .states("Core", ContentId::single(hash.finalize()))
        .unwrap();
    slots.save(2, b"original").unwrap();
    let other = files.identify(Some(chd(MIB, 2))).unwrap();
    assert!(files.states("Core", other).unwrap().load(2).is_err());
    let same = files.identify(Some(chd(MIB, 1))).unwrap();
    assert!(play(&files, same, false));
    let mut reader = chd(MIB, 1);
    let again = files.identify(Some(&mut reader)).unwrap();
    assert_eq!(reader.read, 124);
    assert_eq!(
        files.states("Core", again).unwrap().load(2).unwrap(),
        b"original"
    );
}
