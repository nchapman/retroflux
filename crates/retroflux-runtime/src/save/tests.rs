use std::fs;

use super::*;

#[test]
fn identities_are_unambiguous_and_locks_survive_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str, content: &[u8]| SaveFile::open(dir.path(), name, content, 4);
    let mut file = open("ab", b"c").unwrap();
    let path = file.path().to_owned();
    assert_ne!(path, open("a", b"bc").unwrap().path());
    assert_ne!(path, open("ab", b"d").unwrap().path());
    assert_ne!(path, open("a", b"c").unwrap().path());
    assert_eq!(
        open("../core", b"c").unwrap().path().parent(),
        Some(dir.path().canonicalize().unwrap().as_path())
    );
    assert!(open("ab", b"c").is_err());
    file.autosave(copy(b"data")).unwrap();
    assert!(open("ab", b"c").is_err());
    drop(file);
    assert_eq!(open("ab", b"c").unwrap().original.unwrap(), b"data");
}

#[test]
fn competing_changes_are_preserved_and_temporary_files_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    let open = || SaveFile::open(dir.path(), "test", &b"game"[..], 4).unwrap();
    let path = open().path().to_owned();
    for competing in [Some(b"kept"), Some(b"edit"), None] {
        let file = open();
        if let Some(bytes) = competing {
            fs::write(&path, bytes).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let pending = PendingSave {
            file,
            bytes: b"play".to_vec(),
        };
        assert!(pending.commit().is_err());
        assert_eq!(fs::read(&path).ok(), competing.map(|bytes| bytes.to_vec()));
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1 + usize::from(competing.is_some())
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlink_even_when_target_length_matches() {
    let dir = tempfile::tempdir().unwrap();
    let open = || SaveFile::open(dir.path(), "core", &b"rom"[..], 4);
    let path = open().unwrap().path().to_owned();
    let target = dir.path().join("elsewhere");
    fs::write(&target, b"data").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(open().is_err());
    assert_eq!(fs::read(target).unwrap(), b"data");
}

#[test]
fn rtc_shares_ram_identity_but_not_its_lock_or_payload() {
    let dir = tempfile::tempdir().unwrap();
    let ram = SaveFile::open(dir.path(), "core", &b"rom"[..], 4).unwrap();
    let open = |size| SaveFile::open_rtc(dir.path(), "core", &b"rom"[..], size);
    assert!(open(0).is_err());
    assert!(open(16 * 1024 * 1024 + 1).is_err());
    let rtc = open(2).unwrap();
    assert_eq!(rtc.path(), ram.path().with_extension("rtc"));
    assert!(open(2).is_err());
    PendingSave {
        file: rtc,
        bytes: vec![12, 34],
    }
    .commit()
    .unwrap();
    assert!(!ram.path().exists());
    assert!(open(3).is_err());
    assert_eq!(open(2).unwrap().original.unwrap(), [12, 34]);
}

fn copy(data: &[u8]) -> impl FnOnce(&mut [u8]) -> io::Result<()> {
    |bytes| {
        bytes.copy_from_slice(data);
        Ok(())
    }
}

#[test]
fn checkpoints_advance_the_baseline_for_each_other_and_final_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = SaveFile::open_rtc(dir.path(), "core", &b"rom"[..], 2).unwrap();
    let path = file.path().to_owned();
    for data in [b"01", b"02", b"01"] {
        file.autosave(copy(data)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), data);
    }
    let pending = file.capture_with(copy(b"03")).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"01");
    pending.commit().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"03");
}

#[test]
fn a_partial_read_cannot_replace_the_last_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = SaveFile::open(dir.path(), "core", &b"rom"[..], 4).unwrap();
    file.autosave(copy(b"safe")).unwrap();
    let err = file
        .autosave(|bytes| {
            bytes[0] = 0;
            Err("size changed")
        })
        .unwrap_err();
    assert!(matches!(err, AutosaveError::Capture("size changed")));
    assert_eq!(fs::read(file.path()).unwrap(), b"safe");
    assert_eq!(file.original.unwrap(), b"safe");
}

#[test]
fn edits_after_a_checkpoint_survive_unchanged_saves_and_conflicting_writes() {
    for final_save in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut file = SaveFile::open(dir.path(), "core", &b"rom"[..], 4).unwrap();
        let path = file.path().to_owned();
        file.autosave(copy(b"safe")).unwrap();
        fs::write(&path, b"edit").unwrap();
        file.autosave(copy(b"safe")).unwrap();
        let error = if final_save {
            file.capture_with(copy(b"next"))
                .unwrap()
                .commit()
                .unwrap_err()
        } else {
            let AutosaveError::Publish(err) = file.autosave(copy(b"next")).unwrap_err() else {
                panic!("unexpected capture failure")
            };
            assert_eq!(file.original.unwrap(), b"safe");
            err
        };
        assert!(error.to_string().contains("save changed"));
        assert_eq!(fs::read(path).unwrap(), b"edit");
    }
}
