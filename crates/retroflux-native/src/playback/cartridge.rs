use std::io::{self, Read};
use std::path::{Path, PathBuf};

use retroflux_core::{Host, Rtc, SaveRam};
use retroflux_gb::GameBoy;
use retroflux_pulse::Pulse;
use retroflux_runtime::{AutosaveError, SaveFile};
use retroflux_sdk::{Emulator, NativeSession};

/// A compiled-in emulator. Raw cartridges only: an archive on a matching
/// system may still need an installed core with its own archive reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    GameBoy,
    Pulse,
}

impl Builtin {
    fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        if GameBoy::INFO
            .extensions
            .iter()
            .any(|s| s.eq_ignore_ascii_case(ext))
        {
            Some(Self::GameBoy)
        } else if ext.eq_ignore_ascii_case("pulse") {
            Some(Self::Pulse)
        } else {
            None
        }
    }

    pub fn for_game(system: &str, path: &Path) -> Option<Self> {
        match (system, Self::for_path(path)?) {
            ("gb" | "gbc", Self::GameBoy) => Some(Self::GameBoy),
            ("pulse", Self::Pulse) => Some(Self::Pulse),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pulse => Pulse::INFO.name,
            Self::GameBoy => GameBoy::INFO.name,
        }
    }

    pub fn read(self, path: &Path) -> io::Result<Vec<u8>> {
        let limit = match self {
            Self::Pulse => 1,
            Self::GameBoy => 8 * 1024 * 1024,
        };
        let file = std::fs::File::open(path)?;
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

/// Only compiled-in cores can be selected, never a library from the ROM directory.
pub enum Cartridge {
    Pulse { path: PathBuf, saves: PathBuf },
    GameBoy { path: PathBuf, saves: PathBuf },
}

impl Cartridge {
    pub fn new(path: PathBuf, saves: &Path) -> Result<Self, String> {
        let saves = saves.to_owned();
        match Builtin::for_path(&path) {
            Some(Builtin::GameBoy) => Ok(Self::GameBoy { path, saves }),
            Some(Builtin::Pulse) => Ok(Self::Pulse { path, saves }),
            None => Err("Expected a Game Boy or Pulse cartridge".into()),
        }
    }

    fn builtin(&self) -> Builtin {
        match self {
            Self::Pulse { .. } => Builtin::Pulse,
            Self::GameBoy { .. } => Builtin::GameBoy,
        }
    }

    #[cfg(test)]
    pub fn name(&self) -> &'static str {
        self.builtin().name()
    }

    pub(super) fn paths(&self) -> (&Path, &Path) {
        match self {
            Self::Pulse { path, saves } | Self::GameBoy { path, saves } => (path, saves),
        }
    }

    pub(super) fn read(&self) -> io::Result<Vec<u8>> {
        self.builtin().read(self.paths().0)
    }
}

/// Keep the runtime's content-keyed save locks across pause and resume.
#[derive(Default)]
pub(super) struct Saves {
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
        let Cartridge::GameBoy { saves, .. } = cartridge else {
            return Ok(Self::default());
        };
        let (ram, rtc) = restore_battery(saves, bytes, session, host)?;
        Ok(Self { ram, rtc })
    }
}

pub fn restore_battery<E: Emulator>(
    saves: &Path,
    bytes: &[u8],
    session: &mut NativeSession<E>,
    host: &mut Host<'_>,
) -> Result<(Option<SaveFile>, Option<SaveFile>), retroflux_sdk::CoreError> {
    let mut files = Saves::default();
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
    Ok((files.ram, files.rtc))
}

impl Saves {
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
