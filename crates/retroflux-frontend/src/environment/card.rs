//! Application layout on a removable card. The host supplies the mount
//! points and its device-specific preferences location.
use super::managed;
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
}

impl<D: Profile> Storage<D> {
    pub fn card(device: D, root: &Path) -> Self {
        let data = device.data_directory();
        Self {
            device,
            roms: root.join("ROMs"),
            data: root.join(data),
            saves: root.join("Saves/Retroflux"),
        }
    }

    pub fn local(device: D, root: &Path) -> AppResult<Self> {
        let storage = Self::card(device, root);
        managed::prepare_roms(root)?;
        Ok(storage)
    }

    pub fn split(device: D, card: &Path, data: &Path, saves: &Path) -> Self {
        Self {
            device,
            roms: card.join("ROMs"),
            data: data.join("Retroflux"),
            saves: saves.join("Retroflux"),
        }
    }

    pub fn library(&self) -> Library {
        let mut library = Library {
            root: self.roms.clone(),
            options: Default::default(),
        };
        // Handhelds cannot switch discs during playback, so keep each one launchable.
        library.options.show_discs = true;
        library
    }

    pub fn application<'a>(
        &self,
        extra: impl IntoIterator<Item = &'a str>,
    ) -> AppResult<Application<Game>> {
        Ok(Application::new(self.device.platform(), self.menu(extra)?))
    }

    fn menu<'a>(&self, extra: impl IntoIterator<Item = &'a str>) -> AppResult<Menu> {
        if !self.roms.is_dir() {
            return Err("No ROMs directory on SD card".into());
        }
        std::fs::create_dir_all(&self.data)?;
        std::fs::create_dir_all(&self.saves)?;
        Ok(managed::menu(
            self.library(),
            self.data.clone(),
            &self.data.join("Theme"),
            extra,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulators::bundled_extensions;
    use std::time::{Duration, Instant};

    #[test]
    fn handheld_library_accepts_profile_and_explicit_external_formats() -> AppResult<()> {
        use crate::menu::Message;

        #[derive(Clone, Copy)]
        struct TestDevice;
        impl Profile for TestDevice {
            fn data_directory(self) -> &'static str {
                "data"
            }
            fn platform(self) -> crate::Platform {
                crate::Platform::TrimuiBrick
            }
        }

        let root = tempfile::tempdir()?;
        let storage = Storage::card(TestDevice, root.path());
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
        assert!(menu.apply(Message::Browse(0)).is_none());
        wait(&mut menu);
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
