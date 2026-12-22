//! Run the same compiled-in SDK emulators as the mobile hosts. The desktop
//! worker owns input, pacing and persistence for both kinds of session.
use super::*;
use crate::config::Builtin;
use retroflux_core::{Rtc, SaveRam, SaveState, Step};
use retroflux_frontend::settings::{Edit, Frontend, Snapshot};
use retroflux_native::{Pulse, Settings};
use retroflux_runtime::StateSlots;
use retroflux_sdk::{CoreError, Emulator, NativeSession};

impl Playback {
    pub(super) fn run_native(
        &mut self,
        args: &LaunchConfig,
        builtin: Builtin,
        window: StartWindow<impl FnOnce(DisplayPort) -> bool>,
    ) -> AppResult<()> {
        if args.recording.is_some() {
            return Err("Input recording and replay require a libretro core".into());
        }
        let path = args.content.as_deref().ok_or("Missing cartridge")?;
        let bytes = retroflux_native::read_cartridge(path, &args.directories.save)?;
        match builtin {
            #[cfg(feature = "gb")]
            Builtin::GameBoy => {
                self.cartridge::<retroflux_native::GameBoy>(args, path, bytes, window)
            }
            #[cfg(feature = "gba")]
            Builtin::GameBoyAdvance => {
                self.cartridge::<retroflux_native::GameBoyAdvance>(args, path, bytes, window)
            }
            #[cfg(feature = "nes")]
            Builtin::Nes => self.cartridge::<retroflux_native::Nes>(args, path, bytes, window),
            #[cfg(feature = "snes")]
            Builtin::Snes => self.cartridge::<retroflux_native::Snes>(args, path, bytes, window),
            Builtin::Pulse => self.cartridge::<Pulse>(args, path, bytes, window),
        }
    }

    fn cartridge<E: Emulator>(
        &mut self,
        args: &LaunchConfig,
        path: &Path,
        bytes: Vec<u8>,
        window: StartWindow<impl FnOnce(DisplayPort) -> bool>,
    ) -> AppResult<()> {
        let directory = &args.directories.save;
        std::fs::create_dir_all(directory)?;
        let mut settings =
            Settings::open::<E>(path, directory).map_err(Cartridge::<E>::command_error)?;
        let mut core = NativeSession::<E>::load_with_options(
            retroflux_sdk::Content::Bytes(&bytes),
            &settings.choices(),
        )
        .map_err(|err| format!("Loading {}: {err}", E::INFO.name))?;
        if !self.player.configure(core.av_info()) {
            return Err(format!("Invalid {} mode", E::INFO.name).into());
        }
        let slots = StateSlots::new(
            directory,
            E::INFO.name,
            E::INFO.version,
            Some(bytes.as_slice()),
        )?;
        self.saves = Some(Persistence::native(
            &mut core,
            &mut self.host(),
            args,
            &bytes,
            &slots,
        )?);
        drop(bytes);
        let mut session = Cartridge { core, slots };
        self.run_session(args, &mut session, Some(&mut settings), args.frames, window)
    }
}

// The SDK doesn't keep a copy of the ROM. Retain its state identity even if
// a damaged automatic checkpoint disabled automatic resume for this session.
pub(super) struct Cartridge<E> {
    pub(super) core: NativeSession<E>,
    pub(super) slots: StateSlots,
}

impl<E: Emulator> Session for Cartridge<E> {
    type Error = CoreError;
    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        self.core.step(host)
    }
}

impl<E: Emulator> SaveRam for Cartridge<E> {
    fn save_ram_size(&mut self, host: &mut Host<'_>) -> Result<usize, CoreError> {
        self.core.save_ram_size(host)
    }
    fn read_save_ram(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.core.read_save_ram(host, bytes)
    }
    fn restore_save_ram(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.core.restore_save_ram(host, bytes)
    }
}

impl<E: Emulator> Rtc for Cartridge<E> {
    fn rtc_size(&mut self, host: &mut Host<'_>) -> Result<usize, CoreError> {
        self.core.rtc_size(host)
    }
    fn read_rtc(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.core.read_rtc(host, bytes)
    }
    fn restore_rtc(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.core.restore_rtc(host, bytes)
    }
}

impl<E: Emulator> SaveState for Cartridge<E> {
    fn capture_state(&mut self, host: &mut Host<'_>) -> Result<Vec<u8>, CoreError> {
        self.core.capture_state(host)
    }
    fn restore_state(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.core.restore_state(host, bytes)
    }
}

impl<E: Emulator> Interactive for Cartridge<E> {
    fn command_error(err: CoreError) -> Box<dyn std::error::Error> {
        err
    }
    fn soft_reset(&mut self, _: &mut Host<'_>) -> AppResult<()> {
        self.core.reset().map_err(Self::command_error)
    }
    fn slots(&self, _: &Path) -> AppResult<StateSlots> {
        Ok(self.slots.clone())
    }
    fn supports_slots(&mut self, _: &mut Host<'_>) -> AppResult<bool> {
        Ok(self.core.state_bytes() != 0)
    }
    fn speed_request(&self) -> Option<retroflux_libretro::FastForwardOverride> {
        None
    }
    fn apply_speed(&mut self, _: bool) {}
}

impl<E: Emulator> SessionMenu<Cartridge<E>> for Settings {
    fn front(&mut self) -> &mut Frontend {
        &mut self.front
    }
    fn disable_effect(&mut self) {
        self.disable_effect();
    }
    fn snapshot(&self, _: &mut Cartridge<E>) -> AppResult<Arc<Snapshot>> {
        Ok(self.snapshot::<E>())
    }
    fn edit(
        &mut self,
        edit: Edit,
        session: &mut Cartridge<E>,
        _: &mut Host<'_>,
    ) -> AppResult<String> {
        self.edit(edit, &mut session.core)
            .map_err(Cartridge::<E>::command_error)
    }
}
