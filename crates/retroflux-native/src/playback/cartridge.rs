use std::io::{self, Read};
use std::path::{Path, PathBuf};

use retroflux_audio::Sound;
use retroflux_core::{AvInfo, Host, Rtc, SaveRam};
use retroflux_player::Player;
use retroflux_runtime::{AutosaveError, SaveFile};
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession};

use super::Worker;

pub struct Cartridge {
    kind: Kind,
    path: PathBuf,
    saves: PathBuf,
    bytes: Option<Vec<u8>>,
}

// Keep discovery and dispatch on the same compile-time list. Never open a
// library supplied by a content directory. The SDK owns the extensions.
macro_rules! register {
    ($($(#[$attr:meta])* $variant:ident: $core:ty, $limit:expr, $load:ident;)+) => {
        enum Kind {
            $($(#[$attr])* $variant,)+
        }

        const FORMATS: &[&[&str]] = &[
            $($(#[$attr])* <$core as Emulator>::INFO.extensions,)+
        ];

        impl Cartridge {
            // A zero limit marks path-only disc loaders. In particular, an
            // archived BIN is a Genesis cartridge even in a combined build.
            pub fn member_extensions() -> Vec<String> {
                let mut extensions = Vec::new();
                $(
                    $(#[$attr])*
                    if $limit != 0 {
                        extensions.extend(<$core as Emulator>::INFO.extensions.iter().map(|s| s.to_string()));
                    }
                )+
                extensions
            }

            fn kind(source: &Path, archived: bool) -> Result<Kind, String> {
                let ext = source.extension().and_then(|e| e.to_str()).unwrap_or_default();
                if !archived && ambiguous(ext) {
                    return Err("Ambiguous BIN: use .md for Genesis or .cue/.chd for PlayStation".into());
                }
                $(
                    $(#[$attr])*
                    if (!archived || $limit != 0)
                        && <$core as Emulator>::INFO.extensions.iter().any(|s| s.eq_ignore_ascii_case(ext))
                    {
                        return Ok(Kind::$variant);
                    }
                )+
                Err("Unsupported cartridge for this build".into())
            }

            pub fn name(&self) -> &'static str {
                Self::core_name(&self.kind)
            }

            fn core_name(kind: &Kind) -> &'static str {
                match kind {
                    $($(#[$attr])* Kind::$variant => <$core as Emulator>::INFO.name,)+
                }
            }

            fn limit(kind: &Kind) -> u64 {
                match kind {
                    $($(#[$attr])* Kind::$variant => $limit,)+
                }
            }

            pub(super) fn play(self, player: Player, worker: Worker<'_>, open: impl Fn(AvInfo, u8) -> Option<Sound>) -> Result<(), String> {
                match self.kind {
                    $($(#[$attr])* Kind::$variant => super::play::<$core>(self, player, worker, open, $load),)+
                }
            }
        }
    };
}

#[cfg(any(
    feature = "gb",
    feature = "gba",
    feature = "nes",
    feature = "snes",
    feature = "sega"
))]
const MIB: u64 = 1024 * 1024;
register! {
    #[cfg(feature = "gb")]
    GameBoy: retroflux_gb::GameBoy, 8 * MIB, cartridge;
    #[cfg(feature = "gba")]
    Advance: native_retroflux_gba::Core, 32 * MIB, cartridge;
    #[cfg(feature = "nes")]
    Nes: native_retroflux_nes::Core, 8 * MIB, cartridge;
    #[cfg(feature = "snes")]
    Snes: native_retroflux_snes::Core, 6 * MIB + 512, cartridge;
    #[cfg(feature = "sega")]
    Sega: native_retroflux_genesis::Core, 16 * MIB, cartridge;
    #[cfg(feature = "playstation")]
    PlayStation: native_retroflux_psx::Core, 0, disc;
    Pulse: retroflux_pulse::Pulse, 1, cartridge;
}

/// Use the registered raw cartridge size and file checks in the desktop worker.
pub fn read_cartridge(path: &Path, saves: &Path) -> io::Result<Vec<u8>> {
    Cartridge::new(path.to_owned(), saves)
        .map_err(io::Error::other)?
        .read()
}

fn ambiguous(ext: &str) -> bool {
    FORMATS
        .iter()
        .filter(|list| list.iter().any(|s| s.eq_ignore_ascii_case(ext)))
        .nth(1)
        .is_some()
}

const fn extension_count() -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < FORMATS.len() {
        n += FORMATS[i].len();
        i += 1;
    }
    n
}

// Flatten SDK slices at compile time for hosts that need a static filter.
// The two preview cores share .bin, which cannot select a unique core.
pub const EXTENSIONS: &[&str] = &{
    const COUNT: usize =
        extension_count() - 2 * cfg!(all(feature = "sega", feature = "playstation")) as usize;
    let mut out = [""; COUNT];
    let (mut i, mut n) = (0, 0);
    while i < FORMATS.len() {
        let mut j = 0;
        while j < FORMATS[i].len() {
            let ext = FORMATS[i][j];
            if !(cfg!(all(feature = "sega", feature = "playstation"))
                && matches!(ext.as_bytes(), b"bin"))
            {
                out[n] = ext;
                n += 1;
            }
            j += 1;
        }
        i += 1;
    }
    out
};

impl Cartridge {
    pub fn new(path: PathBuf, saves: &Path) -> Result<Self, String> {
        Ok(Self {
            kind: Self::kind(&path, false)?,
            path,
            saves: saves.to_owned(),
            bytes: None,
        })
    }

    pub fn from_member(
        path: PathBuf,
        saves: &Path,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Self, String> {
        let size = bytes.len() as u64;
        let cart = Self {
            kind: Self::kind(Path::new(name), true)?,
            path,
            saves: saves.to_owned(),
            bytes: Some(bytes),
        };
        Self::check_size(&cart.kind, size).map_err(|e| e.to_string())?;
        Ok(cart)
    }

    pub(super) fn paths(&self) -> (&Path, &Path) {
        (&self.path, &self.saves)
    }

    pub fn check_member(name: &str, size: u64) -> io::Result<()> {
        let kind = Self::kind(Path::new(name), true).map_err(io::Error::other)?;
        Self::check_size(&kind, size)
    }

    fn check_size(kind: &Kind, size: u64) -> io::Result<()> {
        if size == 0 || size > Self::limit(kind) {
            return Err(io::Error::other(format!(
                "Invalid {} cartridge size: {size} bytes",
                Self::core_name(kind)
            )));
        }
        Ok(())
    }

    pub(super) fn read(&mut self) -> io::Result<Vec<u8>> {
        if let Some(bytes) = self.bytes.take() {
            return Ok(bytes);
        }
        let path = self.paths().0;
        if !path.metadata()?.is_file() {
            return Err(io::Error::other(format!(
                "Expected a regular {} cartridge file",
                self.name()
            )));
        }
        let file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        Self::check_size(&self.kind, size)?;
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(io::Error::other("Cartridge size changed while loading"));
        }
        Ok(bytes)
    }
}

pub(super) type Loader<E> =
    fn(&mut Cartridge, &[(&str, &str)]) -> Result<(NativeSession<E>, Vec<u8>), CoreError>;

pub(super) fn cartridge<E: Emulator>(
    cart: &mut Cartridge,
    choices: &[(&str, &str)],
) -> Result<(NativeSession<E>, Vec<u8>), CoreError> {
    let bytes = cart.read()?;
    let session = NativeSession::load_with_options(Content::Bytes(&bytes), choices)?;
    Ok((session, bytes))
}

#[cfg(feature = "playstation")]
fn disc(
    cart: &mut Cartridge,
    choices: &[(&str, &str)],
) -> Result<(NativeSession<native_retroflux_psx::Core>, Vec<u8>), CoreError> {
    use native_retroflux_psx::Core;
    let (path, saves) = cart.paths();
    let bios = &Core::FIRMWARE[0];
    let file = saves.join("system").join(bios.name);
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == bios.size as u64)
    {
        return Err(format!(
            "Place {} ({} bytes) in the system folder under saves",
            bios.name, bios.size
        )
        .into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(bios.size as u64 + 1)
        .read_to_end(&mut bytes)?;
    NativeSession::<Core>::load_path_with_metadata(
        &std::path::absolute(path)?,
        choices,
        &[(bios.name, &bytes)],
        |core| {
            // A one-card image must never be opened as a two-card image.
            let mut id = core.disc_id().to_vec();
            id.extend_from_slice(&(core.save_ram_bytes() as u64).to_le_bytes());
            id
        },
    )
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
        if matches!(cartridge.kind, Kind::Pulse) {
            return Ok(Self::default());
        }
        let (ram, rtc) = restore_battery(&cartridge.saves, bytes, session, host)?;
        let mut files = Self {
            ram,
            rtc,
            ..Self::default()
        };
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
