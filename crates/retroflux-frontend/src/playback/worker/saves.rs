use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_runtime::{
    BatteryId, BatteryRam, ContentId, GameFiles, PendingSave, SaveFile, ShorterSaves, StateSlots,
};

use super::states::Resume;

/// Restore the initial image and track the core's visible RAM layout. The
/// same content must use the same save format in library and headless runs.
pub fn restore_ram(
    files: &GameFiles,
    size: usize,
    session: &mut LibretroSession,
    host: &mut Host<'_>,
) -> Result<BatteryRam, Box<dyn std::error::Error>> {
    // Both cores fill their region with 0xff, then offer less of it once they
    // know what the game uses. RetroArch 69a4f0e, save.c:322-385, saves only
    // that much and loads any length, so its saves can be shorter than ours.
    let shorter = match (session.core_name(), size) {
        ("mGBA", 131_072) => Some(ShorterSaves {
            accepts: |size| MGBA_SIZES.contains(&size),
            fill: 0xff,
        }),
        ("Genesis Plus GX", 65_536) => Some(ShorterSaves {
            accepts: |_| true,
            fill: 0xff,
        }),
        _ => None,
    };
    let file = files.ram_accepting(size, shorter)?;
    file.restore(session, host)?;
    match (session.core_name(), size) {
        ("mGBA", 131_072) => Ok(BatteryRam::prefix(file, &MGBA_SIZES, session, host)?),
        ("Genesis Plus GX", 65_536) => Ok(BatteryRam::trimmed(file, 0xff)),
        _ => Ok(BatteryRam::from(file)),
    }
}

const MGBA_SIZES: [usize; 5] = [512, 8192, 32_768, 65_536, 131_072];

// RetroArch 69a4f0e, config.def.h:1315–1323. One cadence across hosts.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);

/// Keep the runtime's save locks across pause and resume.
pub(super) struct Saves {
    pub warning: String,
    next_checkpoint: Option<Instant>,
    // None only while the writer owns both regions and their locks.
    battery: Option<BatteryFiles>,
    writer: Option<Writer>,
    /// The last failure shown while playing. Retries don't repeat it.
    reported: String,
    /// Absent if the content couldn't be identified.
    pub(super) resume: Option<Resume>,
}

/// Identify a game by its bytes, or a playlist or disc sheet by being one.
pub fn content_id(
    files: &GameFiles,
    session: &LibretroSession,
    path: Option<&Path>,
) -> io::Result<ContentId> {
    if path.is_some_and(is_sheet) {
        return Ok(ContentId::sheet());
    }
    files.identify(session.content_reader()?)
}

fn is_sheet(path: &Path) -> bool {
    const SHEETS: [&str; 6] = ["m3u", "cue", "gdi", "ccd", "toc", "mds"];
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SHEETS.iter().any(|sheet| sheet.eq_ignore_ascii_case(ext)))
}

/// Identify the content once for its saves, states and their owner. Only battery
/// data makes a failure fatal: without it, the game can still be played.
pub(super) fn identify(
    files: &GameFiles,
    path: &Path,
    session: &mut LibretroSession,
    host: &mut Host<'_>,
) -> Result<Option<ContentId>, Box<dyn std::error::Error>> {
    match content_id(files, session, Some(path)) {
        Ok(content) => Ok(Some(content)),
        Err(error) if session.save_ram_size(host)? > 0 || session.rtc_size(host)? > 0 => {
            Err(error.into())
        }
        Err(error) => {
            retroflux_core::log!("warning: states unavailable: {error}");
            Ok(None)
        }
    }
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
            rtc.stage_rtc(session, host)
                .map_err(|e| format!("Reading RTC: {e}"))?;
        }
        Ok(())
    }

    fn publish(&mut self) -> String {
        let mut warnings = Vec::new();
        let mut report = |region, result: io::Result<()>| {
            if let Err(e) = result {
                retroflux_core::log!("{region} save failed, will retry: {e}");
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
            retroflux_core::log!("Battery writer panicked");
        }
    }
}

const WRITER_FAILED: &str = "Battery writer stopped unexpectedly";

impl Saves {
    pub fn restore(
        files: &GameFiles,
        content: Option<ContentId>,
        fresh: bool,
        battery: io::Result<BatteryId>,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let ram = if let size @ 1.. = session.save_ram_size(host)? {
            Some(restore_ram(files, size, session, host)?)
        } else {
            None
        };
        let rtc = if let size @ 1.. = session.rtc_size(host)? {
            let file = files.rtc(size)?;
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
            reported: String::new(),
            resume: None,
        };
        if let Some(content) = content {
            match Resume::open(files, session.core_name(), content, fresh, battery) {
                Ok((resume, warning)) => {
                    saves.resume = Some(resume);
                    saves.warn(warning.unwrap_or_default());
                }
                Err(e) => retroflux_core::log!("warning: states unavailable: {e}"),
            }
        }
        Ok(saves)
    }

    pub fn states(&self) -> Option<&StateSlots> {
        self.resume.as_ref().map(Resume::slots)
    }

    /// Put back the battery data from launch, after a failed state and a reset.
    pub fn rewrite(
        &self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<(), CoreError> {
        let files = self.battery.as_ref().expect("nothing is saving yet");
        if let Some(ram) = &files.ram {
            ram.rewrite(session, host)?;
        }
        if let Some(rtc) = &files.rtc {
            rtc.restore_rtc(session, host)?;
        }
        Ok(())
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
            let announce = self.complete(result);
            // Never catch up missed intervals, even after prolonged I/O.
            self.schedule(clock());
            return Ok(announce);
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
                    retroflux_core::log!("Cannot start battery writer: {e}");
                    self.schedule(now);
                    return Ok(self.report("Battery checkpoint unavailable, will retry"));
                }
            },
        };
        files.stage(session, host)?;
        let jobs = writer.jobs.as_ref().unwrap();
        jobs.try_send(self.battery.take().unwrap())
            .map_err(|_| WRITER_FAILED)?;
        Ok(false)
    }

    /// Whether this is news. A full card would otherwise warn every time.
    fn report(&mut self, warning: &str) -> bool {
        let news = self.reported != warning;
        if news {
            warning.clone_into(&mut self.reported);
            self.warn(warning);
        }
        news && !warning.is_empty()
    }

    pub(super) fn warn(&mut self, warning: &str) {
        if !warning.is_empty() {
            if !self.warning.is_empty() {
                self.warning.push_str("; ");
            }
            self.warning.push_str(warning);
        }
    }

    fn complete(&mut self, (battery, warning): (BatteryFiles, String)) -> bool {
        self.battery = Some(battery);
        self.report(&warning)
    }

    fn drain(&mut self) -> Result<String, String> {
        if self.battery.is_none() {
            let result = self
                .writer
                .as_ref()
                .unwrap()
                .completed
                .recv()
                .map_err(|_| WRITER_FAILED)?;
            self.complete(result);
            return Ok(self.reported.clone());
        }
        Ok(String::new())
    }

    /// A read failure stops playback. Storage warnings are recoverable during
    /// play, but must reach a suspend barrier even after status consumes them.
    pub fn checkpoint<S: SaveRam + Rtc>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<String, String>
    where
        S::Error: std::fmt::Display,
    {
        let drained = self.drain()?;
        let battery = self.battery.as_mut().unwrap();
        battery.stage(session, host)?;
        let warning = battery.publish();
        self.warn(&warning);
        self.reported.clone_from(&warning);
        Ok(if warning.is_empty() { drained } else { warning })
    }

    /// A standby capture borrows the live saves. It neither drains the exit
    /// resources nor grants a receipt for a subsequent shutdown.
    pub fn sleep_resume(
        &mut self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<String, String> {
        let unavailable = "Cannot resume this game into Pause";
        let Some(resume) = self.resume.as_mut() else {
            return Ok(unavailable.into());
        };
        if !super::states::can_resume_paused(session) {
            return Ok(unavailable.into());
        }
        let warning = match automatic_state(session, host) {
            Ok(Some(bytes)) => match resume.commit(&bytes) {
                Ok(()) => return Ok(String::new()),
                Err(error) => format!("Saving sleep state: {error}"),
            },
            Ok(None) => unavailable.into(),
            Err(CoreError::SaveState(reason)) => format!("Capturing sleep state: {reason}"),
            Err(error) => return Err(error.to_string()),
        };
        self.warn(&warning);
        Ok(warning)
    }

    /// Stop reading on core failure, retaining earlier independent captures.
    pub fn capture<S: SaveRam + Rtc>(mut self, session: &mut S, host: &mut Host<'_>) -> Pending
    where
        S::Error: std::fmt::Display,
    {
        let mut pending = Pending::default();
        let mut capture = || -> Result<(), String> {
            self.drain()?;
            let battery = self.battery.take().unwrap();
            if let Some(ram) = battery.ram {
                pending.ram = ram
                    .capture(session, host)
                    .map_err(|e| format!("capturing RAM: {e}"))?;
            }
            if let Some(rtc) = battery.rtc {
                pending.rtc = rtc
                    .capture_rtc(session, host)
                    .map_err(|e| format!("capturing RTC: {e}"))?;
            }
            Ok(())
        };
        pending.error = capture().err();
        pending.resume = self.resume.take();
        pending
    }
}

fn automatic_state(
    session: &mut LibretroSession,
    host: &mut Host<'_>,
) -> Result<Option<Vec<u8>>, CoreError> {
    if session.supports_states(host)? {
        session.capture_state(host).map(Some)
    } else {
        Ok(None)
    }
}

#[derive(Default)]
pub(super) struct Pending {
    ram: Option<PendingSave>,
    rtc: Option<PendingSave>,
    resume: Option<Resume>,
    state: Option<Vec<u8>>,
    error: Option<String>,
}

impl Pending {
    /// Add a state for the next launch, unless the core can't save one now.
    /// That never costs the battery save. RetroArch 69a4f0e,
    /// task_save.c:1410-1427, only logs it too.
    pub fn capture_resume(&mut self, session: &mut LibretroSession, host: &mut Host<'_>) {
        // MAME 2003 0.78 can crash when it restores CPS-2 games.
        if self.error.is_some()
            || self.resume.is_none()
            || session.core_name() == "MAME 2003 (0.78)"
        {
            return;
        }
        match automatic_state(session, host) {
            Ok(state) => self.state = state,
            Err(CoreError::SaveState(reason)) => {
                retroflux_core::log!("warning: couldn't save where to resume: {reason}");
            }
            Err(error) => self.error = Some(format!("capturing resume state: {error}")),
        }
    }

    pub fn has_resume(&self) -> bool {
        self.state.is_some()
    }

    pub fn commit(self) -> Result<(), String> {
        let mut failures: Vec<_> = self.error.into_iter().collect();
        let mut current = failures.is_empty();
        for save in [self.ram, self.rtc].into_iter().flatten() {
            let resized = save.resized();
            if let Err(e) = save.commit() {
                current &= resized;
                failures.push(e.to_string());
            }
        }
        // The resume state must never supersede an unpublished battery image.
        // A resized one can't be published, but its files haven't changed
        // either, so the state is the best way to continue.
        if current
            && let (Some(mut resume), Some(bytes)) = (self.resume, self.state)
            && let Err(e) = resume.commit(&bytes)
        {
            failures.push(format!("saving resume state: {e}"));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
}

#[cfg(test)]
mod tests;
