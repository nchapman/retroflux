//! Headless battery saves and explicit state slots.

use clap::{Arg, Command, value_parser};
use retroflux_core::{Host, Rtc, SaveRam, SaveState};
use retroflux_frontend::playback::{restore_ram, save_directory};
use retroflux_libretro::LibretroSession;
use retroflux_runtime::{BatteryRam, PendingSave, SaveFile, StateSlots, SubsystemIdentity};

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
        "Restore a trusted state (0–9) before the first step, after save RAM and RTC",
    ))
    .arg(slot(
        "save-state",
        "Save the final state to slot 0–9 on clean exit",
    ))
}

pub(super) struct Persistence {
    ram: Option<BatteryRam>,
    rtc: Option<SaveFile>,
    components: Vec<(u32, SaveFile)>,
    target: Option<(StateSlots, u8)>,
}

impl Persistence {
    pub(super) fn restore(
        session: &mut LibretroSession,
        host: &mut Host<'_>,
        args: &crate::config::LaunchConfig,
    ) -> AppResult<Self> {
        let base = &args.directories.save;
        let persist = args.save_ram && args.frames != Some(0);
        let battery = persist && args.content.is_some();
        let scoped;
        let directory = if let Some(path) = &args.content
            && (battery || args.load_state.is_some() || args.save_state.is_some())
        {
            scoped = save_directory(base.clone(), path)
                .map_err(|e| format!("opening save directory: {e}"))?;
            if scoped != *base {
                println!("Playlist saves: {}", scoped.display());
            }
            &scoped
        } else {
            base
        };
        let ram = if battery && let size @ 1.. = session.save_ram_size(host)? {
            let file = SaveFile::open(
                directory,
                session.core_name(),
                session.content_reader()?.ok_or("missing loaded content")?,
                size,
            )
            .map_err(|e| format!("loading save RAM: {e}"))?;
            let ram = restore_ram(file, size, session, host)?;
            let file = ram.file();
            println!("Save RAM: {size} bytes at {}", file.path().display());
            if let Some(warning) = file.warning() {
                eprintln!("warning: Save RAM: {warning}");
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
            if let Some(warning) = file.warning() {
                eprintln!("warning: RTC: {warning}");
            }
            Some(file)
        } else {
            None
        };
        let load = args.load_state;
        let save = args.save_state;
        let states = load.is_some() || save.is_some();
        let identity = session
            .subsystem()
            .filter(|_| states || (persist && session.subsystem_memory().next().is_some()))
            .map(|s| SubsystemIdentity::new(&s.ident, session.component_readers()))
            .transpose()?;
        let mut components = Vec::new();
        if persist && let Some(key) = identity {
            let regions: Vec<_> = session
                .subsystem_memory()
                .map(|(index, m)| (index, m.clone()))
                .collect();
            for (index, region) in regions {
                let id = region.id;
                let size = session.subsystem_memory_size(host, id)?;
                if size == 0 {
                    continue;
                }
                let file = key
                    .open_memory(
                        directory,
                        session.core_name(),
                        index,
                        id,
                        &region.extension,
                        size,
                    )
                    .map_err(|e| format!("loading subsystem memory {id}: {e}"))?;
                file.restore_with(|bytes| session.restore_subsystem_memory(host, id, bytes))?;
                println!(
                    "Slot {} memory {id}: {size} bytes at {}",
                    index + 1,
                    file.path().display()
                );
                if let Some(warning) = file.warning() {
                    eprintln!("warning: subsystem memory {id}: {warning}");
                }
                components.push((id, file));
            }
        }
        let target = if states {
            let slots = if let Some(key) = identity {
                StateSlots::for_subsystem(
                    directory,
                    session.core_name(),
                    session.core_version(),
                    key,
                )?
            } else {
                StateSlots::new(
                    directory,
                    session.core_name(),
                    session.core_version(),
                    session.content_reader()?,
                )?
            };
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
        Ok(Self {
            ram,
            rtc,
            components,
            target,
        })
    }

    pub(super) fn capture(
        self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
        steps: usize,
    ) -> Pending {
        let mut pending = Pending::default();
        if steps != 0 {
            // A failed core read is terminal. Keep earlier captures and frontend
            // preferences eligible for commit, but skip all further reads.
            let capture_battery = || -> Result<(), (&str, retroflux_libretro::CoreError)> {
                if let Some(ram) = self.ram {
                    pending
                        .battery
                        .extend(ram.capture(session, host).map_err(|e| ("RAM", e))?);
                }
                if let Some(file) = self.rtc {
                    pending
                        .battery
                        .push(file.capture_rtc(session, host).map_err(|e| ("RTC", e))?);
                }
                for (id, file) in self.components {
                    let save = file
                        .capture_with(|bytes| session.read_subsystem_memory(host, id, bytes))
                        .map_err(|e| ("subsystem memory", e))?;
                    pending.battery.push(save);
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
        // A failed snapshot doesn't invalidate battery saves.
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
    battery: Vec<PendingSave>,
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
        for save in self.battery {
            if let Err(err) = save.commit() {
                failures.push(err.to_string());
            }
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
