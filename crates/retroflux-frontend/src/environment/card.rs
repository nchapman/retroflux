//! Application layout on a removable card. The host supplies the mount
//! points and its device-specific preferences location.
use super::{Root, directory_exists, managed};
use crate::{AppResult, Application, Library, menu::Menu, playback::Game};
use std::path::{Path, PathBuf};

pub trait Profile: Copy {
    fn data_directory(self) -> &'static str;
    fn platform(self) -> crate::Platform;
}

pub struct Storage<D> {
    pub device: D,
    pub roms: PathBuf,
    pub data: PathBuf,
    pub saves: PathBuf,
    metadata: PathBuf,
}

impl<D: Profile> Storage<D> {
    pub fn card(device: D, root: &Path) -> AppResult<Self> {
        let card = Root::open(root)?;
        let saves = card.directory("Saves")?;
        let mut data = card.path().to_owned();
        for component in Path::new(device.data_directory()).components() {
            let std::path::Component::Normal(name) = component else {
                return Err("Invalid device data directory".into());
            };
            data.push(name);
            directory_exists(&data)?;
        }
        Self::from_card(device, &card, data, &saves)
    }

    pub fn local(device: D, root: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(root)?;
        let storage = Self::card(device, root)?;
        managed::seed_demo(&storage.roms)?;
        Ok(storage)
    }

    pub fn split(device: D, card: &Path, data: &Path, saves: &Path) -> AppResult<Self> {
        Self::from_card(device, &Root::open(card)?, data.join("Retroflux"), saves)
    }

    fn from_card(device: D, card: &Root, data: PathBuf, saves: &Path) -> AppResult<Self> {
        let saves = saves.join("Retroflux");
        // LessUI supplies its own trusted mount points. The application
        // subdirectories beneath them must not themselves be links.
        if data.is_symlink() || saves.is_symlink() {
            return Err("Retroflux data and save directories must not be symbolic links".into());
        }
        Ok(Self {
            device,
            roms: card.directory("ROMs")?,
            data,
            saves,
            metadata: card.directory("ES-DE")?,
        })
    }

    pub fn library(&self) -> Library {
        Library {
            root: self.roms.clone(),
            options: retroflux_library::ListingOptions {
                // Handhelds cannot switch discs during playback.
                show_discs: true,
                data_dir: Some(self.metadata.clone()),
            },
        }
    }

    pub fn application<'a>(
        &self,
        extra: impl IntoIterator<Item = &'a str>,
    ) -> AppResult<Application<Game>> {
        Ok(Application::new(self.device.platform(), self.menu(extra)?))
    }

    fn menu<'a>(&self, extra: impl IntoIterator<Item = &'a str>) -> AppResult<Menu> {
        if !directory_exists(&self.roms)? {
            return Err("No ROMs directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        Ok(managed::menu(
            self.library(),
            self.data.clone(),
            &self.data.join("Theme"),
            extra,
            &[],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulators::bundled_extensions;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy)]
    struct TestDevice;
    impl Profile for TestDevice {
        fn data_directory(self) -> &'static str {
            "data/device/Retroflux"
        }
        fn platform(self) -> crate::Platform {
            crate::Platform::TrimuiBrick
        }
    }

    #[test]
    fn card_layout_reuses_existing_names_in_every_mode() -> AppResult<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let roms = root.join("Roms");
        std::fs::create_dir(&roms)?;
        std::fs::create_dir(root.join("saves"))?;
        std::fs::create_dir(root.join("es-de"))?;
        let direct = Storage::card(TestDevice, &root)?;
        let split = Storage::split(TestDevice, &root, &root, &root)?;
        let local = Storage::local(TestDevice, &root)?;
        assert_eq!(direct.saves, root.join("saves/Retroflux"));
        assert_eq!(split.saves, root.join("Retroflux"));
        for storage in [direct, split, local] {
            assert_eq!(storage.roms, roms);
            assert_eq!(storage.library().options.data_dir, Some(root.join("es-de")));
        }
        assert_eq!(std::fs::read(roms.join("pulse/Pulse.pulse"))?, [0]);
        assert_eq!(root.read_dir()?.count(), 3);
        Ok(())
    }

    #[test]
    fn ambiguous_rom_roots_fail_before_seeding() -> AppResult<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        std::fs::create_dir(root.join("Roms"))?;
        if root.join("ROMs").exists() {
            return Ok(()); // Case-insensitive volume.
        }
        std::fs::create_dir(root.join("ROMs"))?;
        assert!(Storage::card(TestDevice, root).is_err());
        assert!(Storage::split(TestDevice, root, root, root).is_err());
        assert!(Storage::local(TestDevice, root).is_err());
        assert!(!root.join("ROMs/pulse").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn local_never_seeds_through_links() -> AppResult<()> {
        use std::os::unix::fs::symlink;
        for path in [
            "Roms",
            "Roms/pulse",
            "Roms/pulse/Pulse.pulse",
            "saves/Retroflux",
            "data",
            "data/device",
            "data/device/Retroflux",
        ] {
            let temp = tempfile::tempdir()?;
            let outside = tempfile::tempdir()?;
            let link = temp.path().join(path);
            std::fs::create_dir_all(link.parent().unwrap())?;
            if path.ends_with(".pulse") {
                symlink(outside.path().join("missing"), &link)?;
                Storage::local(TestDevice, temp.path())?;
            } else {
                symlink(outside.path(), &link)?;
                assert!(Storage::local(TestDevice, temp.path()).is_err());
            }
            assert!(link.is_symlink());
            assert!(outside.path().read_dir()?.next().is_none());
        }
        Ok(())
    }

    #[test]
    fn loose_demo_gets_a_dismissible_notice_without_changing_the_card() -> AppResult<()> {
        let temp = tempfile::tempdir()?;
        let roms = temp.path().join("Roms");
        std::fs::create_dir(&roms)?;
        std::fs::write(roms.join("Pulse.pulse"), [42])?;
        let storage = Storage::card(TestDevice, temp.path())?;
        let mut menu = storage.menu([])?;
        assert!(menu.can_go_back());
        menu.apply(crate::menu::Message::Back);
        assert!(!menu.can_go_back());
        assert_eq!(std::fs::read(roms.join("Pulse.pulse"))?, [42]);
        assert_eq!(roms.read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn handheld_library_accepts_profile_and_explicit_external_formats() -> AppResult<()> {
        use crate::menu::Message;

        let root = tempfile::tempdir()?;
        let storage = Storage::card(TestDevice, root.path())?;
        let system = storage.roms.join("fixtures");
        std::fs::create_dir_all(&system)?;
        let candidates = [
            "gb", "gbc", "pulse", "gba", "nes", "sfc", "smc", "gdi", "zip",
        ];
        for ext in candidates {
            std::fs::write(system.join(format!("{ext}.{ext}")), [])?;
        }
        let mut menu = storage.menu(["gdi"])?;
        let end = Instant::now() + Duration::from_secs(5);
        let wait = |menu: &mut Menu| {
            while menu.loading() {
                assert!(Instant::now() < end);
                menu.update();
                std::thread::yield_now();
            }
        };
        wait(&mut menu);
        assert!(menu.playable(), "the first system opens directly");
        let names: Vec<_> = (0..)
            .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
            .collect();
        for ext in candidates {
            assert_eq!(
                names.iter().any(|name| name == ext),
                ext == "gdi" || bundled_extensions().contains(&ext),
                "{ext}"
            );
        }
        for ext in ["gb", "gbc", "pulse", "nes", "gba", "sfc", "smc"] {
            assert!(bundled_extensions().contains(&ext), "{ext}");
        }
        Ok(())
    }
}
