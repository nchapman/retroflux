use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_runtime::{AutosaveError, BatteryRam, SaveFile};

// Identical playlist text can refer to unrelated games in different folders.
// Use the same scope as desktop without changing core-owned directories.
pub(super) fn storage(base: PathBuf, path: &Path) -> std::io::Result<PathBuf> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("m3u"))
    {
        return Ok(base);
    }
    let absolute = std::path::absolute(path)?;
    let parent = absolute
        .parent()
        .ok_or_else(|| std::io::Error::other("invalid playlist path"))?;
    let path = parent.canonicalize()?.join(absolute.file_name().unwrap());
    let id = blake3::hash(path.as_os_str().as_encoded_bytes());
    let directory = base.join(format!("playlist-{id}"));
    match std::fs::create_dir(&directory) {
        Ok(()) => (),
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                && directory.symlink_metadata()?.is_dir() => {}
        Err(error) => return Err(error),
    }
    Ok(directory)
}

/// Keep the runtime's content-keyed save locks across pause and resume.
pub(super) struct Saves {
    pub warning: String,
    ram: Option<BatteryRam>,
    rtc: Option<SaveFile>,
}

impl Saves {
    pub fn restore(
        directory: &Path,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let ram = if let size @ 1.. = session.save_ram_size(host)? {
            let file = SaveFile::open(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )?;
            file.restore(session, host)?;
            // Match desktop's handling of cores with variable visible RAM.
            Some(match (session.core_name(), size) {
                ("mGBA", 131_072) => {
                    BatteryRam::prefix(file, &[512, 8192, 32_768, 65_536, 131_072], session, host)?
                }
                ("Genesis Plus GX", 65_536) => BatteryRam::trimmed(file, 0xff),
                _ => BatteryRam::from(file),
            })
        } else {
            None
        };
        let rtc = if let size @ 1.. = session.rtc_size(host)? {
            let file = SaveFile::open_rtc(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )?;
            file.restore_rtc(session, host)?;
            Some(file)
        } else {
            None
        };
        let warning = [
            ("RAM", ram.as_ref().map(BatteryRam::file)),
            ("RTC", rtc.as_ref()),
        ]
        .into_iter()
        .filter_map(|(label, file)| Some(format!("{label}: {}", file?.warning()?)))
        .collect::<Vec<_>>()
        .join("; ");
        Ok(Self { ram, rtc, warning })
    }

    pub fn checkpoint(
        &mut self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<(), AutosaveError<CoreError>> {
        // A failed capture ends the session. A filesystem error still
        // permits saving the independent clock and retrying RAM on exit.
        let mut result = Ok(());
        if let Some(ram) = &mut self.ram {
            result = ram.autosave(session, host);
            if matches!(result, Err(AutosaveError::Capture(_))) {
                return result;
            }
        }
        if let Some(rtc) = &mut self.rtc {
            rtc.autosave(|bytes| session.read_rtc(host, bytes))?;
        }
        result
    }
}

#[test]
fn identical_playlists_in_separate_directories_get_independent_storage() {
    let root = tempfile::tempdir().unwrap();
    let directory = |game: &str| {
        let folder = root.path().join(game);
        std::fs::create_dir_all(&folder).unwrap();
        storage(root.path().into(), &folder.join("game.M3U")).unwrap()
    };
    assert_ne!(directory("first"), directory("other"));
    assert_eq!(directory("first"), directory("first"));
}
