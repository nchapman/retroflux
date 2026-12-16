//! Shared startup and exit policy for paced and headless sessions.

use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_core::{Host, SaveRam, SaveState};
use retroflux_libretro::LibretroSession;
use retroflux_runtime::{PendingSave, SaveFile, StateSlots};

use super::AppResult;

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
        "Restore a trusted state (0–9) before the first step, after save RAM",
    ))
    .arg(slot(
        "save-state",
        "Save the final state to slot 0–9 on clean exit",
    ))
}

pub(super) struct Persistence {
    pub(super) ram: Option<SaveFile>,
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
        let directory = args.get_one::<PathBuf>("save-dir").unwrap();
        let ram = if !args.get_flag("no-save-ram")
            && args.contains_id("content")
            && args.get_one::<usize>("frames") != Some(&0)
            && let size @ 1.. = session.save_ram_size(host)?
        {
            let file = SaveFile::open(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )
            .map_err(|e| format!("loading save RAM: {e}"))?;
            file.restore(session, host)?;
            println!("Save RAM: {size} bytes at {}", file.path().display());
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
        } else {
            None
        };
        Ok(Self { ram, target })
    }

    pub(super) fn capture<S: SaveRam + SaveState>(
        self,
        session: &mut S,
        host: &mut Host<'_>,
        steps: usize,
    ) -> Pending
    where
        S::Error: std::fmt::Display,
    {
        let mut pending = Pending::default();
        if steps != 0
            && let Some(file) = self.ram
        {
            match file.capture(session, host) {
                Ok(save) => pending.ram = Some(save),
                Err(err) => {
                    // A failed core read is terminal. Keep frontend preferences
                    // eligible for commit, but don't call the core for a snapshot.
                    pending.capture_error = Some(match self.target {
                        Some((_, slot)) => {
                            format!("{err}; skipped state slot {slot} after RAM failure")
                        }
                        None => err.to_string(),
                    });
                    return pending;
                }
            }
        }
        // An explicit snapshot is meaningful even if a window was closed
        // before the first step. A failed snapshot doesn't invalidate RAM.
        if let Some((slots, slot)) = self.target {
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
    state: Option<Snapshot>,
    capture_error: Option<String>,
}

struct Snapshot {
    slots: StateSlots,
    slot: u8,
    bytes: Vec<u8>,
}

impl Pending {
    pub(super) fn commit(self) -> AppResult<()> {
        // Publish independently: e.g. unsupported serialization must not
        // discard the battery save or valid option changes from this run.
        let mut failures: Vec<_> = self.capture_error.into_iter().collect();
        if let Some(ram) = self.ram
            && let Err(err) = ram.commit()
        {
            failures.push(err.to_string());
        }
        if let Some(Snapshot { slots, slot, bytes }) = self.state {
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
