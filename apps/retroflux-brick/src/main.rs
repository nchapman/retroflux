//! One SDL host for the physical Brick and its windowed development profile.
mod core;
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

    fn library(&self) -> Library {
        let mut library = Library {
            root: self.roms.clone(),
            options: Default::default(),
        };
        // Brick cannot switch discs during playback, so keep each one launchable.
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
        Ok(Application::new(Platform::TrimuiBrick, menu))
    }
}

fn main() -> AppResult<()> {
    let mut args = std::env::args_os().skip(1);
    let usage = "Usage: retroflux-brick (--local SD_DIRECTORY | --lessui) [--trusted-core LIBRARY EXT[,EXT...]] | --smoke | --probe";
    let (storage, fullscreen) = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--smoke") if args.next().is_none() => return smoke::run(false),
        Some("--probe") if args.next().is_none() => return smoke::run(true),
        Some("--lessui") => (Storage::lessui()?, true),
        Some("--local") => (
            Storage::local(Path::new(&args.next().ok_or(usage)?))?,
            false,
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
    host::run(storage, fullscreen, core)
}

#[cfg(test)]
mod tests {
    use super::*;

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
