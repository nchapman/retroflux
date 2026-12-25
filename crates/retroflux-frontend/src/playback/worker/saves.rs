use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_runtime::{AutosaveError, BatteryRam, PendingSave, SaveFile, StateSlots};

/// Identical playlist text can refer to unrelated games in different folders.
/// Scope frontend saves without changing core-owned directories.
pub fn save_directory(base: PathBuf, path: &Path) -> std::io::Result<PathBuf> {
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

/// Restore the initial image and track the core's visible RAM layout. The
/// same content must use the same save format in library and headless runs.
pub fn restore_ram(
    file: SaveFile,
    size: usize,
    session: &mut LibretroSession,
    host: &mut Host<'_>,
) -> Result<BatteryRam, CoreError> {
    file.restore(session, host)?;
    match (session.core_name(), size) {
        ("mGBA", 131_072) => {
            BatteryRam::prefix(file, &[512, 8192, 32_768, 65_536, 131_072], session, host)
        }
        ("Genesis Plus GX", 65_536) => Ok(BatteryRam::trimmed(file, 0xff)),
        _ => Ok(BatteryRam::from(file)),
    }
}

// Outside the interactive 0–9 range, compatible with desktop libraries.
const RESUME_SLOT: u8 = u8::MAX;

/// Keep the runtime's content-keyed save locks across pause and resume.
pub(super) struct Saves {
    pub warning: String,
    ram: Option<BatteryRam>,
    rtc: Option<SaveFile>,
    pub(super) resume: Option<StateSlots>,
}

impl Saves {
    pub fn restore(
        directory: &Path,
        fresh: bool,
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
            Some(restore_ram(file, size, session, host)?)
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
        let mut saves = Self {
            ram,
            rtc,
            warning,
            resume: None,
        };
        // RetroArch 69a4f0e, runloop.c:4307–4366: load battery before auto-state.
        // Plus rejects pre-step restores; 0.78 can crash on CPS-2 restores.
        if !matches!(session.core_name(), "MAME 2003-Plus" | "MAME 2003 (0.78)")
            && session.supports_states(host)?
        {
            match saves.prepare_resume(directory, session, fresh) {
                Ok((slots, bytes)) => {
                    if let Some(bytes) = bytes {
                        // Rejection may have mutated the core. Only teardown is safe.
                        session.restore_state(host, &bytes).map_err(|e| {
                            format!("automatic resume failed: {e}; launch fresh to skip this state")
                        })?;
                    }
                    saves.resume = Some(slots);
                }
                // Do not overwrite damaged or incompatible states on exit.
                Err(e) => eprintln!("warning: skipping automatic resume: {e}"),
            }
        }
        Ok(saves)
    }

    fn prepare_resume(
        &self,
        directory: &Path,
        session: &LibretroSession,
        fresh: bool,
    ) -> std::io::Result<(StateSlots, Option<Vec<u8>>)> {
        let slots = StateSlots::new(
            directory,
            session.core_name(),
            session.core_version(),
            session.content_reader()?,
        )?;
        let bytes = if fresh {
            None
        } else {
            let battery = [self.ram.as_ref().map(BatteryRam::file), self.rtc.as_ref()];
            slots.load_if_current(RESUME_SLOT, battery.into_iter().flatten())?
        };
        Ok((slots, bytes))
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

    /// Stop reading on core failure, retaining earlier independent captures.
    pub fn capture(self, session: &mut LibretroSession, host: &mut Host<'_>) -> Pending {
        let mut pending = Pending::default();
        let capture = || -> Result<(), String> {
            if let Some(ram) = self.ram {
                pending.ram = ram
                    .capture(session, host)
                    .map_err(|e| format!("capturing RAM: {e}"))?;
            }
            if let Some(rtc) = self.rtc {
                pending.rtc = Some(
                    rtc.capture_rtc(session, host)
                        .map_err(|e| format!("capturing RTC: {e}"))?,
                );
            }
            if let Some(slots) = self.resume {
                let bytes = session
                    .capture_state(host)
                    .map_err(|e| format!("capturing resume state: {e}"))?;
                pending.state = Some((slots, bytes));
            }
            Ok(())
        };
        pending.error = capture().err();
        pending
    }
}

#[derive(Default)]
pub(super) struct Pending {
    ram: Option<PendingSave>,
    rtc: Option<PendingSave>,
    state: Option<(StateSlots, Vec<u8>)>,
    error: Option<String>,
}

impl Pending {
    pub fn commit(self) -> Result<(), String> {
        let mut failures: Vec<_> = self.error.into_iter().collect();
        for save in [self.ram, self.rtc].into_iter().flatten() {
            if let Err(e) = save.commit() {
                failures.push(e.to_string());
            }
        }
        // The resume state must never supersede an unpublished battery image.
        if !failures.is_empty() {
            return Err(failures.join("; "));
        }
        if let Some((slots, bytes)) = self.state {
            slots
                .save(RESUME_SLOT, &bytes)
                .map_err(|e| format!("saving resume state: {e}"))?;
        }
        Ok(())
    }
}

#[test]
fn identical_playlists_in_separate_directories_get_independent_storage() {
    let root = tempfile::tempdir().unwrap();
    let directory = |game: &str| {
        let folder = root.path().join(game);
        std::fs::create_dir_all(&folder).unwrap();
        save_directory(root.path().into(), &folder.join("game.M3U")).unwrap()
    };
    assert_ne!(directory("first"), directory("other"));
    assert_eq!(directory("first"), directory("first"));
}
