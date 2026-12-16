//! Shared startup and exit policy for paced and headless sessions.

use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_core::{Host, SaveRam, SaveState};
use retroflux_libretro::{CoreError, LibretroSession};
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
    ram: Option<SaveFile>,
    target: Option<(StateSlots, u8)>,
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

    pub(super) fn capture(
        self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> AppResult<Pending> {
        let ram = self
            .ram
            .map(|file| file.capture(session, host))
            .transpose()?;
        // A core may not support serialization. Keep the already captured
        // battery save independent; teardown must still succeed for either.
        let state = self.target.map(|(slots, slot)| {
            session
                .capture_state(host)
                .map(|bytes| Snapshot { slots, slot, bytes })
        });
        Ok(Pending { ram, state })
    }
}

#[derive(Default)]
pub(super) struct Pending {
    ram: Option<PendingSave>,
    state: Option<Result<Snapshot, CoreError>>,
}

struct Snapshot {
    slots: StateSlots,
    slot: u8,
    bytes: Vec<u8>,
}

impl Pending {
    pub(super) fn commit(self) -> AppResult<()> {
        if let Some(ram) = self.ram {
            ram.commit()?;
        }
        if let Some(Snapshot { slots, slot, bytes }) = self.state.transpose()? {
            slots
                .save(slot, &bytes)
                .map_err(|e| format!("saving state slot {slot}: {e}"))?;
            println!("Saved state {slot}: {}", slots.path(slot).display());
        }
        Ok(())
    }
}
