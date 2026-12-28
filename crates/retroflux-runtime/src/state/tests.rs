use std::fs;

use super::*;

fn slots(directory: &Path) -> StateSlots {
    named(directory, "core", "1", None)
}

fn named(directory: &Path, core: &str, version: &str, content: Option<&[u8]>) -> StateSlots {
    let content = ContentId::new(content).unwrap();
    let (stem, record) = (directory.join("game"), directory.join("records/game"));
    StateSlots::open(stem, record, core, version, content).unwrap()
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
fn loading_checks_the_core_version_and_content_behind_a_shared_name() {
    let dir = tempfile::tempdir().unwrap();
    let new = |core, version, content| named(dir.path(), core, version, content);
    let state = new("core", "1", Some(b"game"));
    state.save(1, b"data").unwrap();
    assert_eq!(new("core", "1", Some(b"game")).load(1).unwrap(), b"data");
    for other in [
        new("core", "2", Some(b"game")),
        new("cor", "e1", Some(b"game")),
        new("other", "1", Some(b"game")),
        new("core", "1", Some(b"other")),
        new("core", "1", Some(b"")),
        new("core", "1", None),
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
    for index in [0, MAGIC.len() - 1, MAGIC.len(), HEADER - 1, HEADER] {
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
    file.set_len(MAX_FILE + 1).unwrap();
    assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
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
fn preview_follows_the_published_state_and_plain_save_restores_v1() {
    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    assert_eq!(state.preview(0).unwrap_err().kind(), ErrorKind::NotFound);
    state.save_with_preview(0, b"first", &[0, 255]).unwrap();
    let reopened = slots(dir.path());
    assert_eq!(reopened.load(0).unwrap(), b"first");
    assert_eq!(reopened.preview(0).unwrap().unwrap(), [0, 255]);
    let other = named(dir.path(), "core", "2", None);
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
    let file = fs::read(state.path(0)).unwrap();
    assert_eq!(&file[..8], b"RFXSTAT\x01");
    assert_eq!(file.len(), HEADER + 5);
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
    let bytes = vec![0; MAX_STATE_BYTES];
    state.save_with_preview(0, &bytes, &preview).unwrap();
    assert_eq!(state.load(0).unwrap().len(), MAX_STATE_BYTES);
    state.save_with_preview(0, b"a", b"x").unwrap();
    let file = File::options().write(true).open(state.path(0)).unwrap();
    let header_and_preview = file.metadata().unwrap().len() - 1;
    file.set_len(header_and_preview + MAX_STATE_BYTES as u64 + 1)
        .unwrap();
    assert!(state.load(0).is_err());
    assert!(state.preview(0).is_err());
    assert!(state.save(0, b"new").is_err());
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
    for index in [0, MAGIC.len(), HEADER - 1, HEADER, HEADER_V2 - 1, HEADER_V2] {
        let mut bad = good.clone();
        bad[index] ^= 1;
        reject(&bad);
    }
    for length in [0, u32::MAX] {
        let mut bad = good.clone();
        bad[HEADER..HEADER + 4].copy_from_slice(&length.to_le_bytes());
        reject(&bad);
    }
    for len in [HEADER, HEADER_V2, HEADER_V2 + 5, good.len() - 1] {
        reject(&good[..len]);
    }
    let mut extended = good.clone();
    extended.push(0);
    reject(&extended);

    let mut damaged = good;
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert_eq!(state.preview(0).unwrap().unwrap(), b"image");
    assert_eq!(state.load(0).unwrap_err().kind(), ErrorKind::InvalidData);
}

#[test]
fn current_state_ignores_missing_battery_files_but_not_newer_ones_or_damage() {
    use std::time::{Duration, SystemTime};

    let dir = tempfile::tempdir().unwrap();
    let state = slots(dir.path());
    let battery = |extension| {
        let name = format!("game.{extension}");
        let record = dir.path().join("records").join(&name);
        SaveFile::open(dir.path().join(name), &record, 1).unwrap()
    };
    let ram = battery("srm");
    let rtc = battery("rtc");
    let load = || state.load_if_current(7, [&ram, &rtc]);
    assert_eq!(load().unwrap(), None);
    state.save(7, b"payload").unwrap();
    assert_eq!(load().unwrap().unwrap(), b"payload");
    let timestamp = |path: &Path, seconds| {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    timestamp(&state.path(7), 200);
    for file in [&ram, &rtc] {
        fs::write(file.path(), [1]).unwrap();
        timestamp(file.path(), 200);
        assert_eq!(load().unwrap().unwrap(), b"payload");
        timestamp(file.path(), 300);
        assert_eq!(load().unwrap(), None);
        timestamp(file.path(), 100);
    }
    timestamp(rtc.path(), 300);
    let mut damaged = fs::read(state.path(7)).unwrap();
    damaged[HEADER] ^= 1;
    fs::write(state.path(7), damaged).unwrap();
    timestamp(&state.path(7), 200);
    assert_eq!(load().unwrap_err().kind(), ErrorKind::InvalidData);
}
