use std::fs;
use std::io::Cursor;

use super::*;

fn slots(directory: &Path) -> StateSlots {
    named(directory, "core", None)
}

fn named(directory: &Path, core: &str, content: Option<&[u8]>) -> StateSlots {
    let content = ContentId::new(content.map(Cursor::new)).unwrap();
    let (stem, record) = (directory.join("game"), directory.join("records/game"));
    StateSlots::open(stem, record, core, content).unwrap()
}

/// A lock's path for one slot, which never sits beside the state.
fn lock_file(directory: &Path, slot: u8) -> PathBuf {
    directory.join(format!("records/game.{}.lock", StateSlots::extension(slot)))
}

#[test]
fn independent_slots_survive_reopen_and_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::NotFound);
    state.save(0, b"first").unwrap();
    state.save(9, &[0, 255, 42]).unwrap();
    state.save(0, b"x").unwrap();
    let reopened = slots(dir.path());
    assert_eq!(reopened.load(0).unwrap(), b"x");
    assert_eq!(reopened.load(9).unwrap(), [0, 255, 42]);
}

#[test]
fn loading_checks_the_core_and_content_behind_a_shared_name() {
    let dir = tempfile::tempdir().unwrap();
    let new = |core, content| named(dir.path(), core, content);
    let state = new("core", Some(b"game"));
    state.save(1, b"data").unwrap();
    assert_eq!(new("core", Some(b"game")).load(1).unwrap(), b"data");
    for other in [
        new("cor", Some(b"game")),
        new("other", Some(b"game")),
        new("core", Some(b"other")),
        new("core", Some(b"")),
        new("core", None),
    ] {
        assert_eq!(state.path(1), other.path(1));
        let error = other.load(1).unwrap_err();
        assert!(error.to_string().contains("incompatible"), "{error}");
    }
}

#[test]
fn rejects_corruption_in_every_field_truncation_and_trailing_data() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    let path = state.path(0);
    state.save(0, b"payload").unwrap();
    let good = fs::read(&path).unwrap();
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
    };
    for index in 0..=HEADER {
        let mut bad = good.clone();
        bad[index] ^= 1;
        reject(&bad);
    }
    for len in [0, HEADER - 1, HEADER, good.len() - 1] {
        reject(&good[..len]);
    }
    let mut extended = good;
    extended.push(0);
    reject(&extended);
}

#[test]
fn enforces_payload_bounds_before_reading_or_replacing() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    let bytes = vec![0; MAX_STATE_BYTES + 1];
    state.save(0, &bytes[..MAX_STATE_BYTES]).unwrap();
    for invalid in [&[][..], &bytes] {
        assert_eq!(
            state.save(0, invalid).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(state.load(0).unwrap().len(), MAX_STATE_BYTES);
    let file = File::options().write(true).open(state.path(0)).unwrap();
    for len in [(HEADER + MAX_STATE_BYTES) as u64 + 1, MAX_FILE + 1] {
        file.set_len(len).unwrap();
        assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
    }
    assert!(state.save(0, b"new").is_err());
    assert_eq!(file.metadata().unwrap().len(), MAX_FILE + 1);
}

#[test]
fn competing_writer_blocks_only_its_slot_and_preserves_previous_save() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    state.save(0, b"kept").unwrap();
    let lock = storage::lock(&dir.path().join("records/game.state")).unwrap();
    assert!(slots(dir.path()).save(0, b"bad").is_err());
    state.save(1, b"other").unwrap();
    assert_eq!(state.load(0).unwrap(), b"kept");
    drop(lock);
    state.save(0, b"new").unwrap();
}

#[test]
fn refuses_directories_as_state_or_lock_files() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    fs::create_dir(state.path(0)).unwrap();
    assert!(state.load(0).is_err());
    assert!(state.save(0, b"new").is_err());
    assert!(state.path(0).is_dir());
    let lock = lock_file(dir.path(), 1);
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::create_dir(&lock).unwrap();
    assert!(state.save(1, b"new").is_err());
    assert!(lock.is_dir());
    assert!(!state.path(1).exists());
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_to_valid_state_and_lock_files() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    state.save(0, b"kept").unwrap();
    symlink(state.path(0), state.path(1)).unwrap();
    assert!(state.load(1).is_err());
    assert!(state.save(1, b"new").is_err());
    assert!(state.path(1).is_symlink());
    let lock = lock_file(dir.path(), 2);
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    symlink(state.path(0), lock).unwrap();
    assert!(state.save(2, b"new").is_err());
    assert_eq!(state.load(0).unwrap(), b"kept");
}

#[test]
fn preview_follows_the_published_state_until_a_plain_save() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    assert_eq!(state.preview(0).unwrap_err().kind(), ErrorKind::NotFound);
    state.save_with_preview(0, b"first", &[0, 255]).unwrap();
    let reopened = slots(dir.path());
    assert_eq!(reopened.load(0).unwrap(), b"first");
    assert_eq!(reopened.preview(0).unwrap().unwrap(), [0, 255]);
    let other = named(dir.path(), "other", None);
    assert_eq!(other.preview(0).unwrap_err().kind(), ErrorKind::InvalidData);

    let lock = storage::lock(&dir.path().join("records/game.state")).unwrap();
    assert!(state.save_with_preview(0, b"bad", b"bad").is_err());
    assert_eq!(state.preview(0).unwrap().unwrap(), [0, 255]);
    drop(lock);
    state.save_with_preview(0, b"second", b"x").unwrap();
    assert_eq!(state.preview(0).unwrap().unwrap(), b"x");
    assert_eq!(state.load(0).unwrap(), b"second");
    state.save(0, b"plain").unwrap();
    assert_eq!(state.preview(0).unwrap(), None);
    assert_eq!(state.load(0).unwrap(), b"plain");
}

#[test]
fn preview_and_payload_have_independent_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    let preview = vec![42; 256 * 1024];
    state.save_with_preview(0, b"a", &preview).unwrap();
    for bad in [&[][..], &vec![0; preview.len() + 1]] {
        assert_eq!(
            state.save_with_preview(0, b"b", bad).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(state.save_with_preview(0, &[], b"x").is_err());
    assert_eq!(state.preview(0).unwrap().unwrap(), preview);
    assert_eq!(state.load(0).unwrap(), b"a");
}

#[test]
fn preview_verifies_the_header_and_preview_but_not_the_payload() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    let path = state.path(0);
    state.save_with_preview(0, b"payload", b"image").unwrap();
    let good = fs::read(&path).unwrap();
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert_eq!(state.preview(0).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
    };
    // The last header field covers only the state itself.
    for index in (0..HEADER - blake3::OUT_LEN).chain([HEADER]) {
        let mut bad = good.clone();
        bad[index] ^= 1;
        reject(&bad);
    }
    for len in [HEADER - 1, HEADER, HEADER + 5] {
        reject(&good[..len]);
    }
    let mut damaged = good;
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert_eq!(state.preview(0).unwrap().unwrap(), b"image");
    assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
}

#[test]
fn resume_requires_the_battery_files_it_was_saved_with() {
    let dir = tempfile::tempdir().unwrap();
    let files = crate::SaveFolders::within(dir.path())
        .game(None, Path::new("game"), "core")
        .unwrap();
    let state = files
        .states("core", ContentId::new(None::<File>).unwrap())
        .unwrap();
    let resume = || state.resume(files.battery_id().unwrap());
    assert_eq!(resume().unwrap(), None);
    fs::create_dir_all(files.ram_path().parent().unwrap()).unwrap();
    fs::write(files.ram_path(), [1]).unwrap();
    state
        .save_resume(b"payload", files.battery_id().unwrap())
        .unwrap();
    assert_eq!(resume().unwrap().unwrap(), b"payload");

    // A save copied from another device can be older than the resume state.
    fs::write(files.ram_path(), [2]).unwrap();
    File::options()
        .write(true)
        .open(files.ram_path())
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(resume().unwrap(), None);
    fs::remove_file(files.ram_path()).unwrap();
    assert_eq!(resume().unwrap(), None);

    // Damage is an error even when the state is outdated, and can be kept.
    let path = state.path(StateSlots::RESUME);
    let mut damaged = fs::read(&path).unwrap();
    damaged[HEADER] ^= 1;
    fs::write(&path, &damaged).unwrap();
    assert_eq!(resume().unwrap_err().kind(), ErrorKind::InvalidData);
    state.set_aside_resume().unwrap();
    assert_eq!(resume().unwrap(), None);
    assert_eq!(fs::read(with_suffix(&path, "prev")).unwrap(), damaged);
}

#[test]
fn undoing_a_save_restores_the_state_and_preview_it_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    assert!(state.before_save(3).unwrap().is_none());
    state.save_with_preview(3, b"old", b"image").unwrap();
    let old = state.before_save(3).unwrap().unwrap();
    state.save(3, b"new").unwrap();
    state.undo_save(&old).unwrap();
    assert_eq!(old.slot(), 3);
    assert_eq!(state.load(3).unwrap(), b"old");
    assert_eq!(state.preview(3).unwrap().unwrap(), b"image");
}
