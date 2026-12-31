use std::fs;

use super::*;

fn open_ram(directory: &Path, size: usize) -> io::Result<SaveFile> {
    open_file(directory, "srm", size)
}

fn open_rtc(directory: &Path, size: usize) -> io::Result<SaveFile> {
    open_file(directory, "rtc", size)
}

fn open_file(directory: &Path, extension: &str, size: usize) -> io::Result<SaveFile> {
    let name = format!("Game.{extension}");
    SaveFile::open(
        directory.join("saves").join(&name),
        &directory.join("records").join(name),
        size,
        None,
    )
}

#[test]
fn locks_survive_replacement_and_stay_out_of_the_save_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = open_ram(dir.path(), 4).unwrap();
    assert!(open_ram(dir.path(), 4).is_err());
    file.autosave(copy(b"data")).unwrap();
    assert!(open_ram(dir.path(), 4).is_err());
    drop(file);
    let file = open_ram(dir.path(), 4).unwrap();
    assert_eq!(file.original.as_deref(), Some(b"data".as_slice()));
    let names: Vec<_> = fs::read_dir(dir.path().join("saves"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["Game.srm"]);
}

#[test]
fn a_save_and_its_previous_checkpoint_can_be_renamed_together() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = open_ram(dir.path(), 4).unwrap();
    let old = file.path().to_owned();
    file.autosave(copy(b"safe")).unwrap();
    file.autosave(copy(b"last")).unwrap();
    drop(file);
    let new = old.with_file_name("Renamed.srm");
    fs::rename(previous_path(&old), previous_path(&new)).unwrap();
    fs::write(&new, []).unwrap();
    let file = SaveFile::open(new, &dir.path().join("records/Renamed.srm"), 4, None).unwrap();
    assert_eq!(file.original.as_deref(), Some(b"safe".as_slice()));
}

#[test]
fn competing_changes_are_preserved_and_temporary_files_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_ram(dir.path(), 4).unwrap();
    let path = open().path().to_owned();
    let mut kept = 0;
    for competing in [Some(b"kept"), Some(b"edit"), None] {
        let file = open();
        if let Some(bytes) = competing {
            fs::write(&path, bytes).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let pending = PendingSave {
            file,
            image: Image::Whole(b"play".to_vec()),
        };
        let error = pending.commit().unwrap_err().to_string();
        assert_eq!(fs::read(&path).ok(), competing.map(|bytes| bytes.to_vec()));
        // Nothing can retry the last save, so the player keeps both versions.
        let copy = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| error.ends_with(path.to_str().unwrap()))
            .expect("the message names the copy");
        assert_eq!(fs::read(&copy).unwrap(), b"play");
        kept += 1;
        assert_eq!(
            fs::read_dir(path.parent().unwrap()).unwrap().count(),
            kept + usize::from(competing.is_some())
        );
    }
}

#[cfg(unix)]
#[test]
fn saves_have_ordinary_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let mut file = open_ram(dir.path(), 4).unwrap();
    file.autosave(copy(b"data")).unwrap();
    let ordinary = dir.path().join("ordinary");
    fs::write(&ordinary, []).unwrap();
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode();
    assert_eq!(mode(file.path()), mode(&ordinary));
}

#[test]
fn a_shorter_save_is_continued_only_by_a_core_that_accepts_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game.srm");
    let open = |shorter| SaveFile::open(path.clone(), &dir.path().join("record"), 8, shorter);
    let shorter = ShorterSaves {
        accepts: |size| size == 2,
        fill: 0xff,
    };
    fs::write(&path, b"ab").unwrap();
    assert!(open(None).is_err());
    let mut file = open(Some(shorter)).unwrap();
    let full = b"ab\xff\xff\xff\xff\xff\xff";
    assert_eq!(file.original.as_deref(), Some(full.as_slice()));
    file.autosave(copy(full)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"ab", "unchanged");
    file.autosave(copy(b"progress")).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"progress");
    drop(file);
    for other in [&b"abc"[..], b"longer than 8"] {
        fs::write(&path, other).unwrap();
        assert!(open(Some(shorter)).is_err());
        assert_eq!(fs::read(&path).unwrap(), other);
    }
}

#[test]
fn a_compressed_save_explains_itself() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game.srm");
    fs::write(&path, b"#RZIPv\x01#data").unwrap();
    let any = ShorterSaves {
        accepts: |_| true,
        fill: 0,
    };
    let record = dir.path().join("record");
    let error = SaveFile::open(path, &record, 64, Some(any)).err().unwrap();
    assert!(error.to_string().contains("compressed"), "{error}");
}

#[test]
fn a_hidden_or_resized_region_keeps_the_last_save() {
    with_ram(|file, host| {
        let path = file.path().to_owned();
        let mut ram = BatteryRam::from(file);
        ram.autosave(&mut Ram(b"safe"), host).unwrap();
        // PicoDrive hides its save RAM while it's blank.
        ram.autosave(&mut Ram(b""), host).unwrap();
        let error = ram.autosave(&mut Ram(b"longer"), host).unwrap_err();
        assert!(matches!(error, AutosaveError::Publish(_)));
        assert_eq!(fs::read(&path).unwrap(), b"safe");
        ram.autosave(&mut Ram(b"next"), host).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"next");
        assert!(ram.capture(&mut Ram(b""), host).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), b"next");
    });
}

#[cfg(unix)]
#[test]
fn rejects_symlink_even_when_target_length_matches() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_ram(dir.path(), 4);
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
    let ram = open_ram(dir.path(), 4).unwrap();
    let open = |size| open_rtc(dir.path(), size);
    assert!(open(0).is_err());
    assert!(open(16 * 1024 * 1024 + 1).is_err());
    let rtc = open(2).unwrap();
    assert_eq!(rtc.path(), ram.path().with_extension("rtc"));
    assert!(open(2).is_err());
    PendingSave {
        file: rtc,
        image: Image::Whole(vec![12, 34]),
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
    let mut file = open_rtc(dir.path(), 2).unwrap();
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
    let mut file = open_ram(dir.path(), 4).unwrap();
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
        let mut file = open_ram(dir.path(), 4).unwrap();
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

struct Unused;

impl retroflux_core::VideoSink for Unused {
    fn submit_frame(&mut self, _: retroflux_core::VideoFrame<'_>) {
        unreachable!()
    }
}

impl retroflux_core::AudioSink for Unused {
    fn write_samples(&mut self, _: &[retroflux_core::StereoSample]) -> usize {
        unreachable!()
    }
}

impl retroflux_core::InputSource for Unused {
    fn poll(&mut self) {
        unreachable!()
    }
    fn state(&self, _: u32, _: retroflux_core::Control) -> i16 {
        unreachable!()
    }
}

struct Ram(&'static [u8]);

impl retroflux_core::Session for Ram {
    type Error = &'static str;
    fn step(&mut self, _: &mut Host<'_>) -> Result<retroflux_core::Step, Self::Error> {
        unreachable!()
    }
}

impl SaveRam for Ram {
    fn save_ram_size(&mut self, _: &mut Host<'_>) -> Result<usize, Self::Error> {
        Ok(self.0.len())
    }
    fn read_save_ram(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), Self::Error> {
        if bytes.len() != self.0.len() {
            return Err("size changed");
        }
        bytes.copy_from_slice(self.0);
        Ok(())
    }
    fn restore_save_ram(&mut self, _: &mut Host<'_>, _: &[u8]) -> Result<(), Self::Error> {
        unreachable!()
    }
}

fn with_ram(test: impl FnOnce(SaveFile, &mut Host<'_>)) {
    let dir = tempfile::tempdir().unwrap();
    let file = open_ram(dir.path(), 4).unwrap();
    test(
        file,
        &mut Host {
            video: &mut Unused,
            audio: &mut Unused,
            input: &mut Unused,
            av: &mut retroflux_test_host::AvHistory::default(),
        },
    );
}

#[test]
fn prefix_preserves_the_latest_hidden_bytes_across_checkpoints_and_exit() {
    with_ram(|file, host| {
        let path = file.path().to_owned();
        let mut ram = BatteryRam::prefix(file, &[1, 2, 4], &mut Ram(b"abcd"), host).unwrap();
        ram.autosave(&mut Ram(b"12"), host).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"12cd");
        ram.autosave(&mut Ram(b""), host).unwrap();
        let pending = ram.capture(&mut Ram(b"3"), host).unwrap().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"12cd");
        pending.commit().unwrap();
        assert_eq!(fs::read(path).unwrap(), b"32cd");
    });
}

#[test]
fn trimmed_ram_only_publishes_empty_images_over_existing_saves() {
    with_ram(|file, host| {
        let path = file.path().to_owned();
        let mut ram = BatteryRam::trimmed(file, 0x55);
        ram.autosave(&mut Ram(b""), host).unwrap();
        assert!(!path.exists());
        ram.autosave(&mut Ram(b"ab"), host).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abUU");
        ram.capture(&mut Ram(b""), host)
            .unwrap()
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"UUUU");
    });
}

#[test]
fn unexpected_prefix_lengths_are_not_saved() {
    for bytes in [b"abc".as_slice(), b"abcde"] {
        with_ram(|file, host| {
            let mut ram = BatteryRam::prefix(file, &[2, 4, 5], &mut Ram(b"abcd"), host).unwrap();
            assert!(matches!(
                ram.autosave(&mut Ram(bytes), host),
                Err(AutosaveError::Publish(_))
            ));
            assert!(!ram.file().path().exists());
        });
    }
}

#[test]
fn empty_ram_keeps_core_initialization_until_checkpoint_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_ram(dir.path(), 8192);
    let path = open().unwrap().path().to_owned();
    fs::write(&path, []).unwrap();
    let mut file = open().unwrap();
    assert!(!file.has_snapshot());
    file.restore_with::<()>(|_| panic!("overwrote core initialization"))
        .unwrap();
    assert!(open().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"");
    file.autosave(copy(&[7; 8192])).unwrap();
    assert!(open().is_err());
    drop(file);
    assert_eq!(open().unwrap().original.unwrap(), [7; 8192]);
}

#[test]
fn empty_rtc_recovers_previous_checkpoint_even_when_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_rtc(dir.path(), 4).unwrap();
    let mut file = open();
    let path = file.path().to_owned();
    for image in [b"old1", b"old2", b"last"] {
        file.autosave(copy(image)).unwrap();
    }
    drop(file);
    fs::write(&path, []).unwrap();
    let mut recovered = open();
    assert_eq!(recovered.original.as_deref(), Some(b"old2".as_slice()));
    assert_eq!(fs::read(&path).unwrap(), b"");
    recovered.autosave(copy(b"old2")).unwrap();
    drop(recovered);
    assert_eq!(open().original.unwrap(), b"old2");
}

#[test]
fn empty_missing_and_populated_are_distinct_conflict_baselines() {
    for (before, after) in [
        (None, Some(b"".as_slice())),
        (Some(b"".as_slice()), None),
        (Some(b"".as_slice()), Some(b"edit".as_slice())),
        (Some(b"safe".as_slice()), Some(b"".as_slice())),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let open = || open_ram(dir.path(), 4).unwrap();
        let path = open().path().to_owned();
        if let Some(initial) = before {
            fs::write(&path, initial).unwrap();
        }
        let mut file = open();
        if let Some(edit) = after {
            fs::write(&path, edit).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        assert!(matches!(
            file.autosave(copy(b"next")),
            Err(AutosaveError::Publish(_))
        ));
        assert_eq!(fs::read(&path).ok().as_deref(), after);
        assert!(!previous_path(&path).exists());
    }
}

#[test]
fn recovery_rejects_wrong_region_corruption_and_competing_edits() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_ram(dir.path(), 4);
    let mut file = open().unwrap();
    let path = file.path().to_owned();
    let backup = previous_path(&path);
    file.autosave(copy(b"safe")).unwrap();
    file.autosave(copy(b"last")).unwrap();
    drop(file);
    let mut image = fs::read(&backup).unwrap();
    let rtc = path.with_extension("rtc");
    fs::write(&rtc, []).unwrap();
    fs::write(previous_path(&rtc), &image).unwrap();
    assert!(open_rtc(dir.path(), 4).is_err());

    for malformed in [b"abc".as_slice(), b"abcde"] {
        fs::write(&path, malformed).unwrap();
        assert!(open().is_err());
        assert_eq!(fs::read(&path).unwrap(), malformed);
    }
    fs::write(&path, []).unwrap();
    let mut recovered = open().unwrap();
    image[0] ^= 1;
    fs::write(&backup, &image).unwrap();
    assert!(recovered.autosave(copy(b"play")).is_err());
    drop(recovered);
    assert!(open().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"");
    fs::write(&path, b"good").unwrap();
    let mut usable = open().unwrap();
    assert!(usable.warning().is_some());
    usable.autosave(copy(b"play")).unwrap();
    assert_eq!(fs::read(backup).unwrap(), image);
}

#[test]
fn directories_are_not_empty_images_or_missing_checkpoints() {
    let dir = tempfile::tempdir().unwrap();
    let open = || open_ram(dir.path(), 4);
    let path = open().unwrap().path().to_owned();
    fs::create_dir(&path).unwrap();
    assert!(open().is_err());
    fs::remove_dir(&path).unwrap();
    fs::write(&path, []).unwrap();
    fs::create_dir(previous_path(&path)).unwrap();
    assert!(open().is_err());
}

#[cfg(all(debug_assertions, feature = "storage-simulation"))]
#[test]
fn interrupted_rotation_and_repair_preserve_the_recovery_source() {
    use crate::{PUBLISH_PROBE, PublishStage};
    for stage in [PublishStage::Staged, PublishStage::Replaced] {
        let dir = tempfile::tempdir().unwrap();
        let open = || open_ram(dir.path(), 4).unwrap();
        let mut file = open();
        let path = file.path().to_owned();
        let backup = previous_path(&path);
        file.autosave(copy(b"safe")).unwrap();
        let fail: fn(&Path, PublishStage) -> io::Result<()> = match stage {
            PublishStage::Staged => |_, at| {
                if at == PublishStage::Staged {
                    return Err(io::Error::other("before rename"));
                }
                Ok(())
            },
            PublishStage::Replaced => |_, at| {
                if at == PublishStage::Replaced {
                    return Err(io::Error::other("after rename"));
                }
                Ok(())
            },
        };
        let reset = PUBLISH_PROBE.replace(fail);
        let result = file.autosave(copy(b"next"));
        PUBLISH_PROBE.set(reset);
        // Once renamed, the save is in place whether or not the folder syncs.
        let replaced = stage == PublishStage::Replaced;
        assert_eq!(result.is_ok(), replaced);
        assert_eq!(
            fs::read(&path).unwrap(),
            if replaced { b"next" } else { b"safe" }
        );
        assert_eq!(backup.exists(), replaced);
        // Either way this session can keep saving.
        file.autosave(copy(b"next")).unwrap();
        drop(file);
        let source = fs::read(&backup).unwrap();
        fs::write(&path, []).unwrap();
        let mut recovered = open();
        PUBLISH_PROBE.set(fail);
        let result = recovered.autosave(copy(b"play"));
        PUBLISH_PROBE.set(reset);
        assert_eq!(result.is_ok(), replaced);
        drop(recovered);
        assert_eq!(fs::read(backup).unwrap(), source);
        let expected = if stage == PublishStage::Staged {
            b"safe"
        } else {
            b"play"
        };
        assert_eq!(open().original.unwrap(), expected);
    }
}

#[cfg(all(debug_assertions, feature = "storage-simulation"))]
#[test]
fn truncation_after_staging_does_not_replace_the_external_edit() {
    use crate::{PUBLISH_PROBE, PublishStage};
    let dir = tempfile::tempdir().unwrap();
    let mut file = open_ram(dir.path(), 4).unwrap();
    file.autosave(copy(b"safe")).unwrap();
    let reset = PUBLISH_PROBE.replace(|path, stage| {
        if stage == PublishStage::Staged && path.extension().unwrap() == "srm" {
            fs::write(path, [])?;
        }
        Ok(())
    });
    let result = file.autosave(copy(b"play"));
    PUBLISH_PROBE.set(reset);
    assert!(matches!(result, Err(AutosaveError::Publish(_))));
    assert_eq!(fs::read(file.path()).unwrap(), b"");
}
