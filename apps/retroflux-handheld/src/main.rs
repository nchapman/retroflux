//! One SDL host for Linux handhelds and the windowed Brick development profile.
mod display;
mod drivers;
mod host;
mod input;
#[cfg(all(test, feature = "parity"))]
mod parity;
mod power;
mod renderer;
mod session;
mod smoke;
mod standalone;
mod vulkan;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

type Storage = retroflux_handheld::Storage<Device>;
use retroflux_frontend::{AppResult, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Brick,
    Rg40xxV,
}

impl Device {
    const fn title(self) -> &'static str {
        match self {
            Self::Brick => "Retroflux — TrimUI Brick",
            Self::Rg40xxV => "Retroflux — Anbernic RG40XX V",
        }
    }

    const fn size(self) -> (u32, u32) {
        match self {
            Self::Brick => (1024, 768),
            Self::Rg40xxV => (640, 480),
        }
    }
}

impl retroflux_handheld::Profile for Device {
    fn data_directory(self) -> &'static str {
        match self {
            Self::Brick => ".userdata/tg5040/Retroflux",
            Self::Rg40xxV => ".userdata/anbernic/Retroflux",
        }
    }
    fn platform(self) -> Platform {
        match self {
            Self::Brick => Platform::TrimuiBrick,
            Self::Rg40xxV => Platform::Rg40xxV,
        }
    }
}

impl Device {
    fn parse(device: Option<&OsStr>) -> AppResult<Self> {
        match device.and_then(OsStr::to_str) {
            Some("brick") => Ok(Self::Brick),
            Some("rg40xxv") => Ok(Self::Rg40xxV),
            _ => Err("--device requires RETROFLUX_DEVICE=brick or rg40xxv".into()),
        }
    }

    fn storage(device: Option<&OsStr>, root: Option<&OsStr>) -> AppResult<Storage> {
        let device = Self::parse(device)?;
        let root = Path::new(root.ok_or("Missing RETROFLUX_STORAGE")?);
        if !root.is_absolute() {
            return Err("RETROFLUX_STORAGE must be an absolute card root".into());
        }
        Storage::card(device, root)
    }
}

fn ready_marker(path: OsString) -> Option<PathBuf> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        eprintln!("RETROFLUX_READY must be an absolute file path");
        return None;
    }
    Some(path)
}

fn diagnostic(
    args: &[OsString],
    model: Option<&OsStr>,
) -> AppResult<Option<(smoke::Mode, Option<Device>)>> {
    let (flag, fullscreen) = match args {
        [flag] => (flag, false),
        [prefix, flag] if prefix == "--device" => (flag, true),
        _ => return Ok(None),
    };
    let mode = match flag.to_str() {
        Some("--smoke") if !fullscreen => smoke::Mode::Headless,
        Some("--probe") => smoke::Mode::Hardware,
        Some("--probe-offscreen") => smoke::Mode::Offscreen,
        Some("--probe-software") => smoke::Mode::Software,
        _ => return Ok(None),
    };
    let device = fullscreen.then(|| Device::parse(model)).transpose()?;
    Ok(Some((mode, device)))
}

fn main() -> AppResult<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let model = std::env::var_os("RETROFLUX_DEVICE");
    let session = if args.first().is_some_and(|arg| arg == "--device") {
        session::inherited()
    } else {
        None
    };
    if let Some((mode, device)) = diagnostic(&args, model.as_deref())? {
        return smoke::run(mode, device, session);
    }
    let power = if session.is_some() {
        std::env::var_os("RETROFLUX_POWER_FD")
            .map(|fd| {
                fd.to_str()
                    .and_then(session::take_stream)
                    .ok_or("Invalid lifecycle stream")
            })
            .transpose()?
    } else {
        None
    };
    let mut args = args.into_iter();
    let usage = "Usage: retroflux-handheld (--local SD_DIRECTORY | --lessui | --device) [--trusted-core LIBRARY EXT[,EXT...]] | --smoke | [--device] (--probe | --probe-offscreen | --probe-software)";
    let (storage, fullscreen, ready) = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--lessui") => {
            if std::env::var("LESSUI_DEVICE").as_deref() != Ok("brick") {
                return Err("This build requires a TrimUI Brick".into());
            }
            (retroflux_handheld::lessui(Device::Brick)?, true, None)
        }
        Some("--device") => (
            Device::storage(
                model.as_deref(),
                std::env::var_os("RETROFLUX_STORAGE").as_deref(),
            )?,
            true,
            std::env::var_os("RETROFLUX_READY").and_then(ready_marker),
        ),
        Some("--local") => (
            Storage::local(Device::Brick, Path::new(&args.next().ok_or(usage)?))?,
            false,
            None,
        ),
        _ => return Err(usage.into()),
    };
    let core = match args.next() {
        None => None,
        Some(flag) if flag == "--trusted-core" => {
            let path = args.next().ok_or(usage)?;
            let extensions = args
                .next()
                .and_then(|s| s.into_string().ok())
                .ok_or(usage)?;
            if args.next().is_some() {
                return Err(usage.into());
            }
            Some((PathBuf::from(path), extensions))
        }
        _ => return Err(usage.into()),
    };
    host::run(storage, fullscreen, ready, core, session, power)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::{Catalog, Entry};

    #[test]
    fn only_explicit_device_probes_use_the_fullscreen_profile() -> AppResult<()> {
        use smoke::Mode;
        for (flag, mode) in [
            ("--probe", Mode::Hardware),
            ("--probe-software", Mode::Software),
            ("--probe-offscreen", Mode::Offscreen),
        ] {
            let args = ["--device".into(), flag.into()];
            assert!(diagnostic(&args, None).is_err());
            assert!(diagnostic(&args, Some(OsStr::new("unknown"))).is_err());
            for (model, device) in [("brick", Device::Brick), ("rg40xxv", Device::Rg40xxV)] {
                let model = Some(OsStr::new(model));
                assert_eq!(diagnostic(&args, model)?, Some((mode, Some(device))));
                assert_eq!(diagnostic(&args[1..], model)?, Some((mode, None)));
            }
        }
        let smoke = ["--device".into(), "--smoke".into()];
        assert_eq!(diagnostic(&smoke[..1], None)?, None);
        assert_eq!(diagnostic(&smoke, None)?, None);
        assert_eq!(diagnostic(&smoke[1..], None)?, Some((Mode::Headless, None)));
        Ok(())
    }

    #[test]
    fn device_requires_a_known_model_and_an_absolute_card_root() {
        let brick = Some(OsStr::new("brick"));
        let root = Some(OsStr::new("/card"));
        assert!(Device::storage(None, root).is_err());
        assert!(Device::storage(Some(OsStr::new("smartpro")), root).is_err());
        assert!(Device::storage(brick, None).is_err());
        assert!(Device::storage(brick, Some(OsStr::new(""))).is_err());
        assert!(Device::storage(brick, Some(OsStr::new("card"))).is_err());
    }

    #[test]
    fn rg40xxv_uses_the_supplied_library_and_its_own_data_directory() -> AppResult<()> {
        let card = tempfile::tempdir()?;
        let root = card.path();
        let model = Some(OsStr::new("rg40xxv"));
        assert!(Device::storage(model, Some(OsStr::new("card"))).is_err());
        let storage = Device::storage(model, Some(root.as_os_str()))?;
        assert_eq!(storage.device.size(), (640, 480));
        assert_eq!(storage.roms, root.join("ROMs"));
        assert_eq!(storage.saves, root.join("Saves/Retroflux"));
        assert_eq!(storage.data, root.join(".userdata/anbernic/Retroflux"));
        assert!(storage.application([]).is_err());
        std::fs::create_dir_all(storage.roms.join("pulse"))?;
        std::fs::write(storage.roms.join("pulse/Pulse.pulse"), [0])?;
        let mut app = storage.application([])?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        assert!(!app.can_go_back());
        let launch = smoke::fixture_launch(
            &mut app,
            &mut smoke::Headless,
            storage.device.size(),
            deadline,
            std::thread::yield_now,
        )?;
        assert!(app.playable());
        assert!(app.can_go_back());
        assert_eq!(launch.platform, Platform::Rg40xxV);
        assert_eq!(launch.game.name, "Pulse");
        assert!(storage.saves.is_dir() && storage.data.is_dir());
        Ok(())
    }

    #[test]
    fn only_absolute_ready_markers_are_accepted() {
        assert_eq!(ready_marker("".into()), None);
        assert_eq!(ready_marker("ready".into()), None);
        assert_eq!(ready_marker("/run/ready".into()), Some("/run/ready".into()));
    }

    #[test]
    fn only_local_seeds_the_card() -> AppResult<()> {
        let card = tempfile::tempdir()?;
        let root = card.path();
        let device = Device::storage(Some(OsStr::new("brick")), Some(root.as_os_str()))?;
        assert_eq!(device.device.size(), (1024, 768));
        assert_eq!(device.roms, root.join("ROMs"));
        assert_eq!(device.saves, root.join("Saves/Retroflux"));
        assert_eq!(device.data, root.join(".userdata/tg5040/Retroflux"));
        assert!(device.application([]).is_err());
        assert!(root.read_dir()?.next().is_none());

        std::fs::create_dir(&device.roms)?;
        drop(device.application([])?);
        assert!(device.roms.read_dir()?.next().is_none());
        assert!(device.saves.is_dir() && device.data.is_dir());
        let local = Storage::local(Device::Brick, root)?;
        assert_eq!(std::fs::read(local.roms.join("pulse/Pulse.pulse"))?, [0]);
        Ok(())
    }

    #[test]
    fn complete_playlist_groups_individual_discs() -> AppResult<()> {
        let root = tempfile::tempdir()?;
        let storage = Storage::card(Device::Brick, root.path())?;
        let system = storage.roms.join("psx");
        std::fs::create_dir_all(&system)?;
        std::fs::write(system.join("First.chd"), [])?;
        std::fs::write(system.join("Second.chd"), [])?;
        std::fs::write(system.join("Set.m3u"), "First.chd\nSecond.chd\n")?;

        let library = storage.library();
        let catalog = Catalog::new(library.root, library.options);
        let extensions = &["chd", "m3u"];
        let systems = catalog.read_root(extensions)?;
        let [Entry::Folder(folder)] = systems.as_slice() else {
            panic!("Expected only the PlayStation folder");
        };
        let entries = catalog.read_folder(folder, extensions)?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, ["Set"]);
        Ok(())
    }
}
