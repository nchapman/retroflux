//! One SDL host for Linux handhelds and the windowed Brick development profile.
mod core;
mod display;
mod host;
mod input;
#[cfg(all(test, feature = "parity"))]
mod parity;
mod smoke;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use retroflux_frontend::{AppResult, Application, Library, Platform, menu::Menu};
use retroflux_native::{EXTENSIONS, Game};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Brick,
    Rg40xxV,
}

impl Device {
    const fn size(self) -> (u32, u32) {
        match self {
            Self::Brick => (1024, 768),
            Self::Rg40xxV => (640, 480),
        }
    }
}

struct Storage {
    device: Device,
    roms: PathBuf,
    data: PathBuf,
    saves: PathBuf,
}

impl Storage {
    fn card(device: Device, root: &Path) -> Self {
        let data = match device {
            Device::Brick => ".userdata/tg5040/Retroflux",
            Device::Rg40xxV => ".userdata/anbernic/Retroflux",
        };
        Self {
            device,
            roms: root.join("Roms"),
            data: root.join(data),
            saves: root.join("Saves/Retroflux"),
        }
    }

    fn local(root: &Path) -> AppResult<Self> {
        let storage = Self::card(Device::Brick, root);
        std::fs::create_dir_all(&storage.roms)?;
        let pulse = storage.roms.join("Pulse.pulse");
        if !pulse.try_exists()? {
            std::fs::write(pulse, [0])?;
        }
        Ok(storage)
    }

    fn device(device: Option<&OsStr>, root: Option<&OsStr>) -> AppResult<Self> {
        let device = match device.and_then(OsStr::to_str) {
            Some("brick") => Device::Brick,
            Some("rg40xxv") => Device::Rg40xxV,
            _ => return Err("--device requires RETROFLUX_DEVICE=brick or rg40xxv".into()),
        };
        let root = Path::new(root.ok_or("Missing RETROFLUX_STORAGE")?);
        if !root.is_absolute() {
            return Err("RETROFLUX_STORAGE must be an absolute card root".into());
        }
        Ok(Self::card(device, root))
    }

    fn lessui() -> AppResult<Self> {
        fn directory(key: &str) -> AppResult<PathBuf> {
            let path =
                PathBuf::from(std::env::var_os(key).ok_or_else(|| format!("Missing {key}"))?);
            if !path.is_absolute() {
                return Err(format!("Invalid LessUI directory: {key}").into());
            }
            Ok(path)
        }
        if std::env::var("LESSUI_DEVICE").as_deref() != Ok("brick") {
            return Err("This build requires a TrimUI Brick".into());
        }
        Ok(Self {
            device: Device::Brick,
            roms: directory("SDCARD_PATH")?.join("Roms"),
            data: directory("USERDATA_PATH")?.join("Retroflux"),
            saves: directory("SAVES_PATH")?.join("Retroflux"),
        })
    }

    fn library(&self) -> Library {
        let mut library = Library {
            root: self.roms.clone(),
            options: Default::default(),
        };
        // Handhelds cannot switch discs during playback, so keep each one launchable.
        library.options.show_discs = true;
        library
    }

    fn application(&self, core: Option<&core::Core>) -> AppResult<Application<Game>> {
        if !self.roms.is_dir() {
            return Err("No Roms directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        let mut extensions = EXTENSIONS.to_vec();
        if let Some(core) = core {
            extensions.extend(core.extensions());
        }
        let menu = Menu::with_storage(self.library(), self.data.clone(), true, &extensions);
        let platform = match self.device {
            Device::Brick => Platform::TrimuiBrick,
            Device::Rg40xxV => Platform::Rg40xxV,
        };
        Ok(Application::new(platform, menu))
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

fn main() -> AppResult<()> {
    let mut args = std::env::args_os().skip(1);
    let usage = "Usage: retroflux-handheld (--local SD_DIRECTORY | --lessui | --device) [--trusted-core LIBRARY EXT[,EXT...]] | --smoke | --probe";
    let (storage, fullscreen, ready) = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--smoke") if args.next().is_none() => return smoke::run(false),
        Some("--probe") if args.next().is_none() => return smoke::run(true),
        Some("--lessui") => (Storage::lessui()?, true, None),
        Some("--device") => (
            Storage::device(
                std::env::var_os("RETROFLUX_DEVICE").as_deref(),
                std::env::var_os("RETROFLUX_STORAGE").as_deref(),
            )?,
            true,
            std::env::var_os("RETROFLUX_READY").and_then(ready_marker),
        ),
        Some("--local") => (
            Storage::local(Path::new(&args.next().ok_or(usage)?))?,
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
    host::run(storage, fullscreen, ready, core)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_frontend::Event;
    use retroflux_input::Button;

    #[test]
    fn device_requires_a_known_model_and_an_absolute_card_root() {
        let brick = Some(OsStr::new("brick"));
        let root = Some(OsStr::new("/card"));
        assert!(Storage::device(None, root).is_err());
        assert!(Storage::device(Some(OsStr::new("smartpro")), root).is_err());
        assert!(Storage::device(brick, None).is_err());
        assert!(Storage::device(brick, Some(OsStr::new(""))).is_err());
        assert!(Storage::device(brick, Some(OsStr::new("card"))).is_err());
    }

    #[test]
    fn rg40xxv_uses_the_supplied_library_and_its_own_data_directory() -> AppResult<()> {
        let card = tempfile::tempdir()?;
        let root = card.path();
        let model = Some(OsStr::new("rg40xxv"));
        assert!(Storage::device(model, Some(OsStr::new("card"))).is_err());
        let storage = Storage::device(model, Some(root.as_os_str()))?;
        assert_eq!(storage.device.size(), (640, 480));
        assert_eq!(storage.roms, root.join("Roms"));
        assert_eq!(storage.saves, root.join("Saves/Retroflux"));
        assert_eq!(storage.data, root.join(".userdata/anbernic/Retroflux"));
        assert!(storage.application(None).is_err());
        std::fs::create_dir(&storage.roms)?;
        std::fs::write(storage.roms.join("Pulse.pulse"), [0])?;
        let mut app = storage.application(None)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !app.playable() {
            assert!(std::time::Instant::now() < deadline);
            app.update();
            std::thread::yield_now();
        }
        app.draw(&mut smoke::Headless, storage.device.size(), || {})?;
        assert!(!app.can_go_back());
        let launch = app.input(Event::Button(Button::A, false)).unwrap();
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
        let device = Storage::device(Some(OsStr::new("brick")), Some(root.as_os_str()))?;
        assert_eq!(device.device.size(), (1024, 768));
        assert_eq!(device.roms, root.join("Roms"));
        assert_eq!(device.saves, root.join("Saves/Retroflux"));
        assert_eq!(device.data, root.join(".userdata/tg5040/Retroflux"));
        assert!(device.application(None).is_err());
        assert!(root.read_dir()?.next().is_none());

        std::fs::create_dir(&device.roms)?;
        drop(device.application(None)?);
        assert!(device.roms.read_dir()?.next().is_none());
        assert!(device.saves.is_dir() && device.data.is_dir());
        let local = Storage::local(root)?;
        assert_eq!(std::fs::read(local.roms.join("Pulse.pulse"))?, [0]);
        Ok(())
    }

    #[test]
    fn playlist_keeps_individual_discs_visible() -> AppResult<()> {
        let root = tempfile::tempdir()?;
        let storage = Storage::local(root.path())?;
        std::fs::write(storage.roms.join("First.chd"), [])?;
        std::fs::write(storage.roms.join("Second.chd"), [])?;
        std::fs::write(storage.roms.join("Set.m3u"), "First.chd\nSecond.chd\n")?;

        let library = storage.library();
        let entries = library.options.read_root(&library.root, &["chd", "m3u"])?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, ["First", "Second", "Set"]);
        Ok(())
    }
}
