use std::io::{self, Read};
use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam};
use retroflux_gb::GameBoy;
use retroflux_pulse::Pulse;
use retroflux_runtime::{AutosaveError, SaveFile};
use retroflux_sdk::{Emulator, NativeSession};

/// Only compiled-in cores can be selected, never a library from the ROM directory.
pub enum Cartridge {
    Pulse { path: PathBuf, saves: PathBuf },
    GameBoy { path: PathBuf, saves: PathBuf },
}

impl Cartridge {
    pub fn new(path: PathBuf, saves: &Path) -> Result<Self, String> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if GameBoy::INFO
            .extensions
            .iter()
            .any(|s| s.eq_ignore_ascii_case(ext))
        {
            Ok(Self::GameBoy {
                path,
                saves: saves.to_owned(),
            })
        } else if ext.eq_ignore_ascii_case("pulse") {
            Ok(Self::Pulse {
                path,
                saves: saves.to_owned(),
            })
        } else {
            Err("Expected a Game Boy or Pulse cartridge".into())
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Pulse { .. } => Pulse::INFO.name,
            Self::GameBoy { .. } => GameBoy::INFO.name,
        }
    }

    pub(super) fn paths(&self) -> (&Path, &Path) {
        match self {
            Self::Pulse { path, saves } | Self::GameBoy { path, saves } => (path, saves),
        }
    }

    pub(super) fn read(&self) -> io::Result<Vec<u8>> {
        let limit = match self {
            Self::Pulse { .. } => 1,
            Self::GameBoy { .. } => 8 * 1024 * 1024,
        };
        let file = std::fs::File::open(self.paths().0)?;
        let size = file.metadata()?.len();
        if size == 0 || size > limit {
            return Err(io::Error::other(format!(
                "Invalid {} cartridge size: {size} bytes",
                self.name()
            )));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(io::Error::other("Cartridge size changed while loading"));
        }
        Ok(bytes)
    }
}

/// Keep the runtime's content-keyed save locks across pause and resume.
#[derive(Default)]
pub(super) struct Saves {
    pub warning: String,
    ram: Option<SaveFile>,
    rtc: Option<SaveFile>,
}

impl Saves {
    pub fn restore<E: Emulator>(
        cartridge: &Cartridge,
        bytes: &[u8],
        session: &mut NativeSession<E>,
        host: &mut Host<'_>,
    ) -> Result<Self, retroflux_sdk::CoreError> {
        let mut files = Self::default();
        let Cartridge::GameBoy { saves, .. } = cartridge else {
            return Ok(files);
        };
        std::fs::create_dir_all(saves)?;
        if !session.battery().is_empty() {
            let ram = SaveFile::open(saves, E::INFO.name, bytes, session.battery().len())?;
            ram.restore(session, host)?;
            files.ram = Some(ram);
        }
        if !session.rtc().is_empty() {
            let rtc = SaveFile::open_rtc(saves, E::INFO.name, bytes, session.rtc().len())?;
            rtc.restore_rtc(session, host)?;
            files.rtc = Some(rtc);
        }
        files.warning = [("RAM", &files.ram), ("RTC", &files.rtc)]
            .into_iter()
            .filter_map(|(label, file)| {
                let warning = file.as_ref()?.warning()?;
                Some(format!("{label}: {warning}"))
            })
            .collect::<Vec<_>>()
            .join("; ");
        Ok(files)
    }

    pub fn checkpoint<E: Emulator>(
        &mut self,
        session: &mut NativeSession<E>,
        host: &mut Host<'_>,
    ) -> Result<(), AutosaveError<retroflux_sdk::CoreError>> {
        // A failed capture ends the session. A filesystem error still
        // permits saving the independent clock and retrying RAM on exit.
        let mut result = Ok(());
        if let Some(ram) = &mut self.ram {
            result = ram.autosave(|bytes| session.read_save_ram(host, bytes));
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
