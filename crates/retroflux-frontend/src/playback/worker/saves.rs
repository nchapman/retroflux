use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_runtime::{BatteryRam, PendingSave, SaveFile, StateSlots};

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

// RetroArch 69a4f0e, config.def.h:1315–1323. One cadence across hosts.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);

/// Keep the runtime's content-keyed save locks across pause and resume.
pub(super) struct Saves {
    pub warning: String,
    next_checkpoint: Option<Instant>,
    // None only while the writer owns both regions and their locks.
    battery: Option<BatteryFiles>,
    writer: Option<Writer>,
    pub(super) resume: Option<StateSlots>,
}

struct BatteryFiles {
    ram: Option<BatteryRam>,
    rtc: Option<SaveFile>,
}

impl BatteryFiles {
    fn stage<S: SaveRam + Rtc>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), String>
    where
        S::Error: std::fmt::Display,
    {
        if let Some(ram) = &mut self.ram {
            ram.stage(session, host)
                .map_err(|e| format!("Reading RAM: {e}"))?;
        }
        if let Some(rtc) = &mut self.rtc {
            rtc.stage(|bytes| session.read_rtc(host, bytes))
                .map_err(|e| format!("Reading RTC: {e}"))?;
        }
        Ok(())
    }

    fn publish(&mut self) -> String {
        let mut warnings = Vec::new();
        let mut report = |region, result: io::Result<()>| {
            if let Err(e) = result {
                eprintln!("{region} save failed, will retry: {e}");
                warnings.push(format!("{region} save failed, will retry"));
            }
        };
        if let Some(ram) = &mut self.ram {
            report("RAM", ram.publish_staged());
        }
        if let Some(rtc) = &mut self.rtc {
            report("RTC", rtc.publish_staged());
        }
        warnings.join("; ")
    }
}

struct Writer {
    jobs: Option<SyncSender<BatteryFiles>>,
    completed: Receiver<(BatteryFiles, String)>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn spawn(
        mut publish: impl FnMut(&mut BatteryFiles) -> String + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, pending) = mpsc::sync_channel(1);
        let (done, completed) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("battery-writer".into())
            .spawn(move || {
                while let Ok(mut battery) = pending.recv() {
                    let warning = publish(&mut battery);
                    if done.send((battery, warning)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            completed,
            thread: Some(thread),
        })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Also drain an accepted job on playback errors. There can only be
        // one reply, so the thread never needs us to receive before joining.
        drop(self.jobs.take());
        if self.thread.take().unwrap().join().is_err() {
            eprintln!("Battery writer panicked");
        }
    }
}

const WRITER_FAILED: &str = "Battery writer stopped unexpectedly";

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
            next_checkpoint: None,
            battery: Some(BatteryFiles { ram, rtc }),
            writer: None,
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
            let files = self.battery.as_ref().unwrap();
            let battery = [files.ram.as_ref().map(BatteryRam::file), files.rtc.as_ref()];
            slots.load_if_current(RESUME_SLOT, battery.into_iter().flatten())?
        };
        Ok((slots, bytes))
    }

    pub fn schedule(&mut self, now: Instant) {
        self.next_checkpoint = self
            .battery
            .as_ref()
            .filter(|b| b.ram.is_some() || b.rtc.is_some())
            .map(|_| now + CHECKPOINT_INTERVAL);
    }

    /// Called only after a successful step. Return whether to wake the host for a warning.
    pub fn after_step<S: SaveRam + Rtc>(
        &mut self,
        clock: impl Fn() -> Instant,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<bool, String>
    where
        S::Error: std::fmt::Display,
    {
        self.after_step_with(clock, session, host, || {
            Writer::spawn(BatteryFiles::publish)
        })
    }

    fn after_step_with<S: SaveRam + Rtc>(
        &mut self,
        clock: impl Fn() -> Instant,
        session: &mut S,
        host: &mut Host<'_>,
        spawn: impl FnOnce() -> io::Result<Writer>,
    ) -> Result<bool, String>
    where
        S::Error: std::fmt::Display,
    {
        let Some(files) = self.battery.as_mut() else {
            let result = match self.writer.as_ref().unwrap().completed.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err(WRITER_FAILED.into()),
            };
            self.complete(result);
            // Never catch up missed intervals, even after prolonged I/O.
            self.schedule(clock());
            return Ok(!self.warning.is_empty());
        };
        let Some(due) = self.next_checkpoint else {
            return Ok(false);
        };
        let now = clock();
        if now < due {
            return Ok(false);
        }
        // Start before taking the locks. A spawn failure leaves pause and
        // exit fully functional and must not fall back to synchronous I/O.
        let writer = match &self.writer {
            Some(writer) => writer,
            None => match spawn() {
                Ok(writer) => self.writer.insert(writer),
                Err(e) => {
                    eprintln!("Cannot start battery writer: {e}");
                    self.warn("Battery checkpoint unavailable, will retry");
                    self.schedule(now);
                    return Ok(true);
                }
            },
        };
        files.stage(session, host)?;
        let jobs = writer.jobs.as_ref().unwrap();
        jobs.try_send(self.battery.take().unwrap())
            .map_err(|_| WRITER_FAILED)?;
        Ok(false)
    }

    fn warn(&mut self, warning: &str) {
        if !warning.is_empty() {
            if !self.warning.is_empty() {
                self.warning.push_str("; ");
            }
            self.warning.push_str(warning);
        }
    }

    fn complete(&mut self, (battery, warning): (BatteryFiles, String)) {
        self.battery = Some(battery);
        self.warn(&warning);
    }

    fn drain(&mut self) -> Result<(), String> {
        if self.battery.is_none() {
            let result = self
                .writer
                .as_ref()
                .unwrap()
                .completed
                .recv()
                .map_err(|_| WRITER_FAILED)?;
            self.complete(result);
        }
        Ok(())
    }

    pub fn checkpoint<S: SaveRam + Rtc>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), String>
    where
        S::Error: std::fmt::Display,
    {
        self.drain()?;
        let battery = self.battery.as_mut().unwrap();
        battery.stage(session, host)?;
        let warning = battery.publish();
        self.warn(&warning);
        Ok(())
    }

    /// Stop reading on core failure, retaining earlier independent captures.
    pub fn capture<S: SaveRam + Rtc + SaveState>(
        mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Pending
    where
        S::Error: std::fmt::Display,
    {
        let mut pending = Pending::default();
        let capture = || -> Result<(), String> {
            self.drain()?;
            let battery = self.battery.take().unwrap();
            if let Some(ram) = battery.ram {
                pending.ram = ram
                    .capture(session, host)
                    .map_err(|e| format!("capturing RAM: {e}"))?;
            }
            if let Some(rtc) = battery.rtc {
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

#[cfg(test)]
mod tests;
