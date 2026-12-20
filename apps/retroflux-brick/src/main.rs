//! One SDL host for the physical Brick and its windowed development profile.
mod display;
mod host;
mod input;
#[cfg(all(test, feature = "parity"))]
mod parity;
mod smoke;

use std::path::{Path, PathBuf};

use retroflux_frontend::{AppResult, Application, Library, Platform, menu::Menu};
use retroflux_native::{EXTENSIONS, Game};

struct Storage {
    roms: PathBuf,
    data: PathBuf,
    saves: PathBuf,
}

impl Storage {
    fn local(root: &Path) -> AppResult<Self> {
        let roms = root.join("Roms");
        std::fs::create_dir_all(&roms)?;
        let pulse = roms.join("Pulse.pulse");
        if !pulse.try_exists()? {
            std::fs::write(pulse, [0])?;
        }
        Ok(Self {
            roms,
            data: root.join(".userdata/tg5040/Retroflux"),
            saves: root.join("Saves/Retroflux"),
        })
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
            roms: directory("SDCARD_PATH")?.join("Roms"),
            data: directory("USERDATA_PATH")?.join("Retroflux"),
            saves: directory("SAVES_PATH")?.join("Retroflux"),
        })
    }

    fn application(&self) -> AppResult<Application<Game>> {
        if !self.roms.is_dir() {
            return Err("No Roms directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        let library = Library {
            root: self.roms.clone(),
            options: Default::default(),
        };
        let menu = Menu::with_storage(library, self.data.clone(), true, EXTENSIONS);
        Ok(Application::new(Platform::TrimuiBrick, menu))
    }
}

fn main() -> AppResult<()> {
    let mut args = std::env::args_os().skip(1);
    match (
        args.next().as_deref().and_then(|s| s.to_str()),
        args.next(),
        args.next(),
    ) {
        (Some("--smoke"), None, None) => smoke::run(false),
        (Some("--probe"), None, None) => smoke::run(true),
        (Some("--lessui"), None, None) => host::run(Storage::lessui()?, true),
        (Some("--local"), Some(root), None) => host::run(Storage::local(Path::new(&root))?, false),
        _ => {
            Err("Usage: retroflux-brick --local SD_DIRECTORY | --lessui | --smoke | --probe".into())
        }
    }
}
