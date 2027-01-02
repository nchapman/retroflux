//! Application layout on a removable card. The host supplies the mount
//! points and its device-specific preferences location.
use super::catalog::{Mode, Policy};
use super::{Root, directory_exists};
use crate::{AppResult, Application, Library, menu::Menu, playback::Game};
use std::io::Write;
use std::path::{Path, PathBuf};

pub trait Profile {
    fn data_directory(&self) -> &str;
    fn platform(&self) -> crate::Platform;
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
        seed_demo(&storage.roms)?;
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
        let policy = Policy::new(Mode::RequestLaunch, extra);
        let mut menu = Menu::catalog(self.library(), self.data.clone(), &policy);
        policy.remind_loose_games(&self.roms, &mut menu);
        menu.load_optional_theme(&self.data.join("Theme"));
        if let Ok(value) = std::env::var("RETROFLUX_GAME_TRANSITION") {
            menu.configure_game_transition(&value);
        }
        Ok(menu)
    }
}

/// Seed only a development card, never an existing user card.
fn seed_demo(root: &Path) -> std::io::Result<()> {
    let system = root.join("pulse");
    if !directory_exists(&system).map_err(std::io::Error::other)? {
        std::fs::create_dir_all(&system)?;
    }
    match std::fs::File::create_new(system.join("Pulse.pulse")) {
        Ok(mut demo) => demo.write_all(&[0]),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy)]
    struct TestDevice;
    impl Profile for TestDevice {
        fn data_directory(&self) -> &str {
            "data/device/Retroflux"
        }
        fn platform(&self) -> crate::Platform {
            crate::Platform::TrimuiBrick
        }
    }

    #[test]
    fn launch_transition_seeds_an_editable_session_preference() -> AppResult<()> {
        use crate::menu::Message;
        use retroflux_ui::clean::Transition;

        // Exercise the real launcher environment without mutating other tests.
        if std::env::var("RETROFLUX_GAME_TRANSITION").as_deref() != Ok("instant") {
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "environment::card::tests::launch_transition_seeds_an_editable_session_preference",
                ])
                .env("RETROFLUX_GAME_TRANSITION", "instant")
                .status()?;
            assert!(status.success());
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let storage = Storage::local(TestDevice, temp.path())?;
        let mut menu = storage.menu([])?;
        assert_eq!(menu.transition(), Transition::Instant);
        menu.apply(Message::Settings);
        menu.apply(Message::AppTab(1));
        menu.apply(Message::Step(0, true));
        assert_eq!(menu.transition(), Transition::Reveal);
        Ok(())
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

    fn settle(menu: &mut Menu) {
        let end = Instant::now() + Duration::from_secs(5);
        while menu.loading() {
            assert!(Instant::now() < end);
            menu.update();
            std::thread::yield_now();
        }
    }

    #[test]
    fn catalog_and_preferences_follow_their_respective_roots() -> AppResult<()> {
        use crate::emulators::InstalledCores;
        use crate::environment::location::Location;
        use crate::menu::Message;
        let root = tempfile::tempdir()?;
        let private = tempfile::tempdir()?;
        let data = tempfile::tempdir()?;
        let saves = tempfile::tempdir()?;
        let split = Storage::split(TestDevice, root.path(), data.path(), saves.path())?;
        let system = split.roms.join("pulse");
        std::fs::create_dir_all(&system)?;
        for file in [
            "Pulse.pulse",
            "First.chd",
            "Second.chd",
            "Disk.FDS",
            "Ignored.fake",
        ] {
            std::fs::write(system.join(file), [])?;
        }
        std::fs::write(system.join("Set.m3u"), "First.chd\nSecond.chd\n")?;
        std::fs::write(split.roms.join("retroflux.toml"), "[invalid")?;
        std::fs::write(system.join("custom.info"), "supported_extensions = fake")?;
        let desktop = Root::open(root.path())?;
        let policy = Policy::new(Mode::RequestLaunch, []);
        let open_card = || split.menu([]);
        let open_private = || {
            let location = Location {
                folder: root.path().into(),
            };
            let opened = location.open(&InstalledCores::Package(root.path().into()))?;
            Ok(opened.menu(private.path()))
        };
        let open_desktop = || {
            Ok(Menu::catalog(
                desktop.library()?,
                desktop.path().into(),
                &policy,
            ))
        };
        let layouts: [(&dyn Fn() -> AppResult<Menu>, u16); 3] = [
            (&open_card, 110),
            (&open_private, 115),
            (&open_desktop, 120),
        ];
        for (open, percent) in layouts {
            let mut menu = open()?;
            settle(&mut menu);
            assert_eq!(menu.percent(), 100);
            menu.apply(Message::Browse(0));
            settle(&mut menu);
            let names: Vec<_> = (0..)
                .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
                .collect();
            assert_eq!(names, ["Disk", "Pulse", "Set"]);
            menu.apply(Message::Zoom(percent));
            settle(&mut menu);
            menu.shutdown()?;
        }
        for (open, percent) in layouts {
            let mut menu = open()?;
            settle(&mut menu);
            assert_eq!(menu.percent(), percent);
            menu.shutdown()?;
        }
        assert!(!split.roms.join(".retroflux").exists());
        assert!(!split.saves.join(".retroflux").exists());
        Ok(())
    }

    #[test]
    fn registered_formats_and_explicit_extras_do_not_override_system_rules() -> AppResult<()> {
        use crate::menu::Message;
        let root = tempfile::tempdir()?;
        let storage = Storage::card(TestDevice, root.path())?;
        for file in ["psx/Game.CBN", "psx/Ignored.extra", "fixtures/Custom.extra"] {
            let path = storage.roms.join(file);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(path, [])?;
        }
        let mut menu = storage.menu([])?;
        settle(&mut menu);
        menu.apply(Message::Browse(0));
        settle(&mut menu);
        assert_eq!(menu.apply(Message::Browse(0)).unwrap().name, "Game");
        menu.apply(Message::Back);
        drop(menu);
        let mut menu = storage.menu(["extra"])?;
        settle(&mut menu);
        menu.apply(Message::Browse(0));
        settle(&mut menu);
        assert_eq!(menu.apply(Message::Browse(0)).unwrap().name, "Custom");
        menu.apply(Message::Back);
        menu.apply(Message::Browse(1));
        settle(&mut menu);
        assert_eq!(menu.apply(Message::Browse(0)).unwrap().name, "Game");
        assert!(menu.apply(Message::Browse(1)).is_none());
        Ok(())
    }
}
