//! Shared startup and exit policy, plus opt-in windowed battery checkpoints.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_libretro::LibretroSession;
use retroflux_runtime::{AutosaveError, PendingSave, SaveFile, StateSlots};

use super::AppResult;

// Command-line and interactive slots are restricted to 0–9.
const RESUME_SLOT: u8 = u8::MAX;

pub(super) fn arguments(run: Command) -> Command {
    let slot = |name, help| {
        Arg::new(name)
            .long(name)
            .value_name("SLOT")
            .value_parser(value_parser!(u8).range(0..=9))
            .help(help)
    };
    run.arg(slot(
        "load-state",
        "Restore a trusted state (0–9) before the first step, after save RAM and RTC",
    ))
    .arg(slot(
        "save-state",
        "Save the final state to slot 0–9 on clean exit",
    ))
    .arg(
        Arg::new("autosave-interval")
            .long("autosave-interval")
            .value_name("SECONDS")
            .value_parser(value_parser!(u32).range(1..))
            .conflicts_with_all(["headless", "inspection", "recording", "no-save-ram"])
            .help(
                "Periodically save battery RAM and RTC during windowed play (default: exit only)",
            ),
    )
}

pub(super) struct BatteryRam {
    file: SaveFile,
    layout: RamLayout,
}

enum RamLayout {
    Fixed,
    GenesisPlusGx,
    Mgba(Vec<u8>),
}

impl From<SaveFile> for BatteryRam {
    fn from(file: SaveFile) -> Self {
        Self {
            file,
            layout: RamLayout::Fixed,
        }
    }
}

enum RamRead<'a> {
    Full,
    Trimmed(usize),
    Prefix(&'a mut [u8], usize),
}

impl RamLayout {
    fn plan<S: SaveRam>(
        &mut self,
        file: &SaveFile,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<Option<RamRead<'_>>, S::Error> {
        if matches!(self, RamLayout::Fixed) {
            return Ok(Some(RamRead::Full));
        }
        let size = session.save_ram_size(host)?;
        Ok(match self {
            RamLayout::Mgba(_) if size == 0 => None,
            RamLayout::Mgba(image) if matches!(size, 512 | 8192 | 32_768 | 65_536 | 131_072) => {
                Some(RamRead::Prefix(image, size))
            }
            // Genesis Plus GX trims trailing erased bytes. A completely
            // erased save only needs publishing if it replaces a prior image.
            RamLayout::GenesisPlusGx if size == 0 && !file.has_snapshot() => None,
            RamLayout::GenesisPlusGx if size <= 65_536 => Some(RamRead::Trimmed(size)),
            // Let the adapter reject any unexpected length.
            _ => Some(RamRead::Full),
        })
    }
}

impl RamRead<'_> {
    fn read<S: SaveRam>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
        bytes: &mut [u8],
    ) -> Result<(), S::Error> {
        match self {
            Self::Full => session.read_save_ram(host, bytes),
            Self::Trimmed(size) => {
                bytes[size..].fill(0xff);
                session.read_save_ram(host, &mut bytes[..size])
            }
            Self::Prefix(image, size) => {
                session.read_save_ram(host, &mut image[..size])?;
                bytes.copy_from_slice(image);
                Ok(())
            }
        }
    }
}

fn resume_bytes(
    slots: &StateSlots,
    battery: [Option<&SaveFile>; 2],
) -> io::Result<Option<Vec<u8>>> {
    let bytes = match slots.load(RESUME_SLOT) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    // A newer standalone battery save (e.g. from `run`) must not be rolled
    // back by a core that includes RAM in its state.
    let modified = slots.path(RESUME_SLOT).metadata()?.modified()?;
    for file in battery.into_iter().flatten() {
        let meta = match file.path().metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if meta.modified()? > modified {
            return Ok(None);
        }
    }
    Ok(Some(bytes))
}

fn resume_target(
    session: &mut LibretroSession,
    host: &mut Host<'_>,
    directory: &Path,
    resume: bool,
    battery: [Option<&SaveFile>; 2],
) -> AppResult<Option<(StateSlots, u8)>> {
    // Before the first step, Plus rejects restores and the original 0.78
    // core can crash restoring CPS-2 games. Don't create a startup snapshot.
    if matches!(session.core_name(), "MAME 2003-Plus" | "MAME 2003 (0.78)")
        || !session.supports_states(host)?
    {
        return Ok(None);
    }
    // Compute the content identity once and keep it for the exit snapshot.
    let prepare = || -> io::Result<_> {
        let slots = StateSlots::new(
            directory,
            session.core_name(),
            session.core_version(),
            session.content_reader()?,
        )?;
        let bytes = if resume {
            resume_bytes(&slots, battery)?
        } else {
            None
        };
        Ok((slots, bytes))
    };
    let (slots, bytes) = match prepare() {
        Ok(state) => state,
        Err(err) => {
            // Don't replace a damaged, inaccessible or incompatible state
            // just because the user opened the game.
            eprintln!("warning: skipping automatic resume: {err}");
            return Ok(None);
        }
    };
    if let Some(bytes) = bytes {
        // A failed core call may have mutated RAM. Only teardown is safe;
        // don't continue playing or capture exit saves.
        session.restore_state(host, &bytes).map_err(|err| {
            format!("automatic resume failed: {err}; launch fresh to skip this state")
        })?;
    }
    Ok(Some((slots, RESUME_SLOT)))
}

// A playlist identifies media relative to its own directory. Two unrelated
// games may both contain exactly "Disc 1.chd\nDisc 2.chd". Scope frontend
// storage without changing content IDs, state headers or core-owned paths.
fn save_directory(args: &ArgMatches) -> io::Result<PathBuf> {
    let base = args.get_one::<PathBuf>("save-dir").unwrap();
    let Some(content) = args.get_one::<PathBuf>("content") else {
        return Ok(base.clone());
    };
    if !content
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u"))
        || args.contains_id("recording")
        || args.get_one::<usize>("frames") == Some(&0)
        || (args.get_flag("headless")
            && args.get_flag("no-save-ram")
            && !args.contains_id("load-state")
            && !args.contains_id("save-state"))
    {
        return Ok(base.clone());
    }
    // Resolve the directory, not a final symlink: cores see the supplied
    // filename and may resolve sibling paths relative to that name.
    let absolute = std::path::absolute(content)?;
    let parent = absolute
        .parent()
        .ok_or_else(|| io::Error::other("invalid playlist path"))?;
    let path = parent.canonicalize()?.join(absolute.file_name().unwrap());
    let id = blake3::hash(path.as_os_str().as_encoded_bytes());
    let directory = base.join(format!("playlist-{id}"));
    match std::fs::create_dir(&directory) {
        Ok(()) => (),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && directory.symlink_metadata()?.is_dir() => {}
        Err(e) => return Err(e),
    }
    println!("Playlist saves: {}", directory.display());
    Ok(directory)
}

pub(super) struct Persistence {
    pub(super) directory: PathBuf,
    pub(super) autosave_interval: Option<Duration>,
    pub(super) ram: Option<BatteryRam>,
    pub(super) rtc: Option<SaveFile>,
    pub(super) target: Option<(StateSlots, u8)>,
}

impl Persistence {
    /// No audio device, clock deadline or pending display upload exists yet.
    /// Restore before starting any of them so every service sees the new AV mode.
    pub(super) fn restore(
        session: &mut LibretroSession,
        host: &mut Host<'_>,
        args: &ArgMatches,
    ) -> AppResult<Self> {
        let storage = save_directory(args).map_err(|e| format!("opening save directory: {e}"))?;
        let directory = storage.as_path();
        let battery = !args.contains_id("recording")
            && !args.get_flag("no-save-ram")
            && args.contains_id("content")
            && args.get_one::<usize>("frames") != Some(&0);
        let ram = if battery && let size @ 1.. = session.save_ram_size(host)? {
            let file = SaveFile::open(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )
            .map_err(|e| format!("loading save RAM: {e}"))?;
            file.restore(session, host)?;
            println!("Save RAM: {size} bytes at {}", file.path().display());
            let mut ram = BatteryRam::from(file);
            if session.core_name() == "mGBA" && size == 128 * 1024 {
                let mut image = vec![0; size];
                session.read_save_ram(host, &mut image)?;
                ram.layout = RamLayout::Mgba(image);
            } else if session.core_name() == "Genesis Plus GX" && size == 64 * 1024 {
                ram.layout = RamLayout::GenesisPlusGx;
            }
            Some(ram)
        } else {
            None
        };
        let rtc = if battery
            && let size @ 1.. = session
                .rtc_size(host)
                .map_err(|e| format!("checking RTC: {e}"))?
        {
            let file = SaveFile::open_rtc(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )
            .map_err(|e| format!("loading RTC: {e}"))?;
            file.restore_rtc(session, host)
                .map_err(|e| format!("restoring RTC: {e}"))?;
            println!("RTC: {size} bytes at {}", file.path().display());
            Some(file)
        } else {
            None
        };
        let load = args.get_one::<u8>("load-state").copied();
        let save = args.get_one::<u8>("save-state").copied();
        let target = if load.is_some() || save.is_some() {
            let slots = StateSlots::new(
                directory,
                session.core_name(),
                session.core_version(),
                session.content_reader()?,
            )?;
            if let Some(slot) = load {
                let bytes = slots
                    .load(slot)
                    .map_err(|e| format!("loading state slot {slot}: {e}"))?;
                session.restore_state(host, &bytes)?;
                println!("Loaded state {slot}: {}", slots.path(slot).display());
            }
            save.map(|slot| (slots, slot))
        } else if battery && let Ok(Some(&resume)) = args.try_get_one::<bool>("ui-resume") {
            resume_target(
                session,
                host,
                directory,
                resume,
                [ram.as_ref().map(|r| &r.file), rtc.as_ref()],
            )?
        } else {
            None
        };
        let autosave_interval = args
            .get_one::<u32>("autosave-interval")
            .map(|&seconds| Duration::from_secs(seconds.into()));
        Ok(Self {
            directory: storage,
            ram,
            rtc,
            target,
            autosave_interval,
        })
    }

    pub(super) fn autosave_interval(&self) -> Option<Duration> {
        self.autosave_interval
            .filter(|_| self.ram.is_some() || self.rtc.is_some())
    }

    /// Stop at the first failure. In particular, do not call the core again
    /// after a failed region read, even for an exit snapshot.
    pub(super) fn autosave<S: SaveRam + Rtc>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), (&'static str, AutosaveError<S::Error>)> {
        if self.autosave_interval().is_none() {
            return Ok(());
        }
        if let Some(ram) = &mut self.ram
            && let Some(plan) = ram
                .layout
                .plan(&ram.file, session, host)
                .map_err(|e| ("RAM", AutosaveError::Capture(e)))?
        {
            ram.file
                .autosave(|bytes| plan.read(session, host, bytes))
                .map_err(|err| ("RAM", err))?;
        }
        if let Some(file) = &mut self.rtc {
            file.autosave(|bytes| session.read_rtc(host, bytes))
                .map_err(|err| ("RTC", err))?;
        }
        Ok(())
    }

    /// End playback on checkpoint failure without abandoning independent saves.
    pub(super) fn after_failure<S: SaveRam + Rtc + SaveState>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
        steps: usize,
        (region, failure): (&str, AutosaveError<S::Error>),
    ) -> Pending
    where
        S::Error: std::fmt::Display,
    {
        let (mut pending, reason) = match failure {
            AutosaveError::Capture(error) => (Pending::default(), error.to_string()),
            AutosaveError::Publish(error) => {
                (self.capture(session, host, steps), error.to_string())
            }
        };
        let mut message = format!("autosaving {region}: {reason}");
        if let Some(extra) = pending.capture_error.take() {
            message.push_str(&format!("; {extra}"));
        }
        pending.capture_error = Some(message);
        pending
    }

    pub(super) fn capture<S: SaveRam + Rtc + SaveState>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
        steps: usize,
    ) -> Pending
    where
        S::Error: std::fmt::Display,
    {
        let mut pending = Pending::default();
        if steps != 0 {
            // A failed core read is terminal. Keep earlier captures and frontend
            // preferences eligible for commit, but skip all further reads.
            let capture_battery = || -> Result<(), (&str, S::Error)> {
                if let Some(mut ram) = self.ram
                    && let Some(plan) = ram
                        .layout
                        .plan(&ram.file, session, host)
                        .map_err(|e| ("RAM", e))?
                {
                    pending.ram = Some(
                        ram.file
                            .capture_with(|bytes| plan.read(session, host, bytes))
                            .map_err(|e| ("RAM", e))?,
                    );
                }
                if let Some(file) = self.rtc {
                    pending.rtc = Some(file.capture_rtc(session, host).map_err(|e| ("RTC", e))?);
                }
                Ok(())
            };
            if let Err((region, err)) = capture_battery() {
                let mut message = format!("capturing {region}: {err}");
                if let Some((_, slot)) = self.target {
                    message.push_str(&format!(
                        "; skipped state slot {slot} after {region} failure"
                    ));
                }
                pending.capture_error = Some(message);
                return pending;
            }
        }
        // An explicit snapshot is meaningful even if a window was closed
        // before the first step. A failed snapshot doesn't invalidate battery saves.
        if let Some((slots, slot)) = self.target
            && (slot != RESUME_SLOT || steps != 0)
        {
            match session.capture_state(host) {
                Ok(bytes) => pending.state = Some(Snapshot { slots, slot, bytes }),
                Err(err) => pending.capture_error = Some(err.to_string()),
            }
        }
        pending
    }
}

#[derive(Default)]
pub(super) struct Pending {
    pub(super) options: Option<super::options::PendingOptions>,
    ram: Option<PendingSave>,
    rtc: Option<PendingSave>,
    state: Option<Snapshot>,
    capture_error: Option<String>,
}

struct Snapshot {
    slots: StateSlots,
    slot: u8,
    bytes: Vec<u8>,
}

impl Pending {
    pub(super) fn failed_command(reason: String) -> Self {
        Self {
            capture_error: Some(format!(
                "{reason}; skipped exit snapshots after core failure"
            )),
            ..Self::default()
        }
    }

    pub(super) fn commit(self) -> AppResult<()> {
        // Publish independently: e.g. unsupported serialization must not
        // discard the battery save or valid option changes from this run.
        let mut failures: Vec<_> = self.capture_error.into_iter().collect();
        for save in [self.ram, self.rtc].into_iter().flatten() {
            if let Err(err) = save.commit() {
                failures.push(err.to_string());
            }
        }
        if let Some(Snapshot { slots, slot, bytes }) = self.state
            && (slot != RESUME_SLOT || failures.is_empty())
        {
            match slots.save(slot, &bytes) {
                Ok(()) => println!("Saved state {slot}: {}", slots.path(slot).display()),
                Err(err) => failures.push(format!("saving state slot {slot}: {err}")),
            }
        }
        if let Some(options) = self.options
            && let Err(err) = options.commit()
        {
            failures.push(format!("saving core options: {err}"));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; ").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosaves_are_opt_in_and_only_available_for_windowed_play() {
        let parse = |extra: &[&str]| {
            crate::cli().try_get_matches_from(
                ["retroflux", "run", "--core", "unused", "game"]
                    .into_iter()
                    .chain(extra.iter().copied()),
            )
        };
        let interval = |args: ArgMatches| {
            args.subcommand_matches("run")
                .unwrap()
                .get_one::<u32>("autosave-interval")
                .copied()
        };
        assert_eq!(interval(parse(&[]).unwrap()), None);
        assert_eq!(
            interval(parse(&["--autosave-interval", "1"]).unwrap()),
            Some(1)
        );
        for value in ["0", "-1", "0.5", "4294967296"] {
            assert!(parse(&["--autosave-interval", value]).is_err());
        }
        for mode in [
            &["--headless", "--frames", "10"][..],
            &["--record-input", "recording"],
            &["--replay-input", "recording"],
            &["--list-options"],
            &["--list-controllers"],
            &["--no-save-ram"],
        ] {
            let mut args = vec!["--autosave-interval", "60"];
            args.extend_from_slice(mode);
            assert_eq!(
                parse(&args).unwrap_err().kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn either_battery_region_enables_the_requested_interval() {
        let dir = tempfile::tempdir().unwrap();
        let interval = Some(Duration::from_secs(10));
        let mut saves = Persistence {
            directory: dir.path().to_owned(),
            autosave_interval: interval,
            ram: None,
            rtc: None,
            target: None,
        };
        assert_eq!(saves.autosave_interval(), None);
        saves.rtc = Some(SaveFile::open_rtc(dir.path(), "core", &b"rom"[..], 2).unwrap());
        assert_eq!(saves.autosave_interval(), interval);
        saves.rtc = None;
        saves.ram = Some(
            SaveFile::open(dir.path(), "core", &b"rom"[..], 4)
                .unwrap()
                .into(),
        );
        assert_eq!(saves.autosave_interval(), interval);
        saves.autosave_interval = None;
        assert_eq!(saves.autosave_interval(), None);
    }
}
