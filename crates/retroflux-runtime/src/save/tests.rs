use std::fs;

use super::*;

#[test]
fn identities_are_unambiguous_and_locks_survive_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str, content: &[u8]| SaveFile::open(dir.path(), name, content, 4);
    let file = open("ab", b"c").unwrap();
    let path = file.path().to_owned();
    assert_ne!(path, open("a", b"bc").unwrap().path());
    assert_ne!(path, open("ab", b"d").unwrap().path());
    assert_ne!(path, open("a", b"c").unwrap().path());
    assert_eq!(
        open("../core", b"c").unwrap().path().parent(),
        Some(dir.path().canonicalize().unwrap().as_path())
    );
    assert!(open("ab", b"c").is_err());
    let pending = PendingSave {
        file,
        bytes: b"data".to_vec(),
    };
    pending.replace().unwrap();
    assert!(open("ab", b"c").is_err());
    drop(pending);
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
