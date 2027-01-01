//! Keep option files and live core choices on the worker.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::settings::{
    CoreOption, CoreOptionCategory, DiscStatus, Edit, Field, Frontend, InputDescriptor,
    MenuPreferences, Snapshot,
};
use retroflux_core::Host;
use retroflux_input::PLAYERS;
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_player::Player;
use retroflux_runtime::{OptionFile, SaveFolders};

type Choices = BTreeMap<String, String>;

pub enum EditResult {
    Reply(&'static str),
    Refresh(&'static str),
}

pub struct Settings {
    directory: PathBuf,
    files: MenuPreferences,
    pub core: Choices,
    pub front: Frontend,
}

fn fields(front: &Frontend) -> Choices {
    front
        .fields()
        .into_iter()
        .map(|(key, _, value)| (key, value))
        .collect()
}

impl Settings {
    pub fn open(
        name: &str,
        path: &Path,
        folders: &SaveFolders,
        library: Option<&Path>,
    ) -> std::io::Result<Self> {
        // A trusted library identifies a core by its path and layers menu choices
        // over those saved by `run --save-dir Saves`. Apps identify their
        // cores by name and the library by its saves.
        let settings = folders.settings();
        let (directory, identity, mut base) = match library {
            Some(library) => {
                let defaults = OptionFile::open(&folders.saves, library)?;
                (settings, library, defaults.values().clone())
            }
            None => {
                let directory = if Path::new(name).file_name() == Some(name.as_ref()) {
                    settings.join(name)
                } else {
                    settings.join(blake3::hash(name.as_bytes()).to_hex().as_str())
                };
                (directory, folders.saves.as_path(), Choices::new())
            }
        };
        // MAME 2003-Plus queues an eight-second overlay during content load,
        // before we can resume. Leave game warnings and saved choices alone.
        if name == "MAME 2003-Plus" {
            base.entry("mame2003-plus_skip_disclaimer".into())
                .or_insert_with(|| "enabled".into());
        }
        let file = OptionFile::open(&directory, identity)?.open_menu()?;
        let mut files = MenuPreferences::open(file, Some(path), base)?;
        let mut front = Frontend::default();
        files.frontend_defaults = fields(&front);
        front.load(&files.frontend);
        let core = files.core.clone();
        Ok(Self {
            directory,
            files,
            core,
            front,
        })
    }

    pub fn snapshot(
        &self,
        session: &mut LibretroSession,
        player: &Player,
    ) -> Result<Arc<Snapshot>, CoreError> {
        Ok(Arc::new(Snapshot {
            geometry: player.mode().map(|mode| mode.geometry),
            disc: session.disc_status()?.map(|disc| DiscStatus {
                current: disc.current,
                count: disc.count,
            }),
            front: self.front.clone(),
            game: self.files.has_game(),
            options: session
                .options()
                .iter()
                .map(|option| CoreOption {
                    key: option.key.clone(),
                    description: option.description.clone(),
                    info: option.info.clone(),
                    category: option.category.clone(),
                    description_categorized: option.description_categorized.clone(),
                    info_categorized: option.info_categorized.clone(),
                    values: option.values.clone(),
                    labels: option.labels.clone(),
                    default: option.default.clone(),
                    value: option.value.clone(),
                    visible: option.visible,
                })
                .collect(),
            categories: session
                .option_categories()
                .iter()
                .map(|category| CoreOptionCategory {
                    key: category.key.clone(),
                    description: category.description.clone(),
                    info: category.info.clone(),
                })
                .collect(),
            descriptors: session
                .input_descriptors()
                .iter()
                .map(|descriptor| InputDescriptor {
                    port: descriptor.port,
                    device: descriptor.device,
                    index: descriptor.index,
                    id: descriptor.id,
                    description: descriptor.description.clone(),
                })
                .collect(),
        }))
    }

    fn save(&mut self, game: bool) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        self.files.save(game, &fields(&self.front), &self.core)
    }

    fn save_edit(&mut self, game: bool) -> EditResult {
        if let Err(error) = self.save(game) {
            retroflux_core::log!("Saving preferences: {error}");
            return EditResult::Reply("Could not apply changes");
        }
        EditResult::Reply(if game {
            "Saved for game"
        } else {
            "Saved for system"
        })
    }

    pub fn edit(
        &mut self,
        edit: Edit,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<EditResult, CoreError> {
        match edit {
            Edit::Set(Field::Core(key), value) => {
                match session.set_option(&key, &value) {
                    Ok(()) => (),
                    Err(CoreError::Option { .. }) => {
                        return Ok(EditResult::Reply("Could not apply changes"));
                    }
                    Err(error) => return Err(error),
                }
                self.core.insert(key, value);
                session.refresh_option_visibility(host)?;
            }
            Edit::Set(Field::Pad(port, _) | Field::StickDpad(port), _) if port >= PLAYERS => {
                return Ok(EditResult::Reply("Invalid port"));
            }
            Edit::Set(Field::Shortcut(i), _) if i >= self.front.shortcuts.buttons.len() => {
                return Ok(EditResult::Reply("Invalid shortcut"));
            }
            Edit::Set(field, value) => self.front.set(field, &value),
            Edit::Restore => {
                self.core = self.files.defaults();
                self.front = Frontend::default();
                let changes: Vec<_> = session
                    .options()
                    .iter()
                    .filter_map(|option| {
                        let value = self
                            .core
                            .get(&option.key)
                            .filter(|v| option.values.contains(v))
                            .unwrap_or(&option.default);
                        (option.value != *value).then(|| (option.key.clone(), value.clone()))
                    })
                    .collect();
                for (key, value) in changes {
                    session.set_option(&key, &value)?;
                }
                session.refresh_option_visibility(host)?;
                return Ok(EditResult::Refresh("Defaults restored for this session"));
            }
            Edit::Save { game } => return Ok(self.save_edit(game)),
        }
        Ok(EditResult::Refresh(""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_video::Scale;

    #[test]
    fn saving_preferences_retries_the_write_without_refreshing_live_settings() {
        let dir = tempfile::tempdir().unwrap();
        let folders = SaveFolders::within(dir.path());
        std::fs::create_dir(&folders.saves).unwrap();
        let open = || Settings::open("Core", &dir.path().join("a"), &folders, None).unwrap();
        let mut settings = open();
        settings.front.set(Field::Fast, "4");
        std::fs::create_dir_all(settings.directory.parent().unwrap()).unwrap();
        std::fs::write(&settings.directory, []).unwrap();
        assert!(matches!(
            settings.save_edit(true),
            EditResult::Reply("Could not apply changes")
        ));
        std::fs::remove_file(&settings.directory).unwrap();
        assert!(matches!(
            settings.save_edit(true),
            EditResult::Reply("Saved for game")
        ));
        assert_eq!(open().front.fast, 4);
    }

    #[test]
    fn mame_plus_disclaimer_is_a_default_not_a_forced_choice() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folders = SaveFolders::within(root);
        std::fs::create_dir(&folders.saves).unwrap();
        let library = root.join("arcade.so");
        std::fs::write(&library, []).unwrap();
        let key = "mame2003-plus_skip_disclaimer";
        for identity in [None, Some(library.as_path())] {
            let open = |game: &str| {
                Settings::open("MAME 2003-Plus", &root.join(game), &folders, identity).unwrap()
            };
            let mut system = open("a");
            assert_eq!(system.core, Choices::from([(key.into(), "enabled".into())]));
            system.core.insert(key.into(), "disabled".into());
            system.save(false).unwrap();
            let mut game = open("a");
            assert_eq!(game.core[key], "disabled");
            game.core = game.files.defaults();
            game.save(true).unwrap();
            assert_eq!(open("a").core[key], "enabled");
            assert_eq!(open("b").core[key], "disabled");
        }
        let cli = root.join("other.so");
        std::fs::write(&cli, []).unwrap();
        let choices = Choices::from([(key.into(), "disabled".into())]);
        OptionFile::open(&folders.saves, &cli)
            .unwrap()
            .commit(&choices)
            .unwrap();
        let saved =
            Settings::open("MAME 2003-Plus", &root.join("a"), &folders, Some(&cli)).unwrap();
        assert_eq!(saved.core, choices);
        let other = Settings::open("MAME 2003 (0.78)", &root.join("a"), &folders, None).unwrap();
        assert!(other.core.is_empty());
    }

    #[test]
    fn legacy_system_and_new_game_scaling_round_trip_independently() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folders = SaveFolders::within(root);
        std::fs::create_dir(&folders.saves).unwrap();
        let open = |game: &str| Settings::open("Core", &root.join(game), &folders, None).unwrap();
        let mut system = open("a");
        let legacy = Choices::from([("scale".into(), "Integer".into())]);
        std::fs::create_dir_all(&system.directory).unwrap();
        system.files.save(false, &legacy, &Choices::new()).unwrap();
        let mut game = open("a");
        assert_eq!(game.front.video.scale, Scale::WholeRows);
        game.front.set(Field::Aspect, "Base");
        game.front.set(Field::Scale, "IntegerPixels");
        game.save(true).unwrap();
        let mut game = open("a");
        assert_eq!(game.front.video.scale, Scale::Integer);
        assert_eq!(open("b").front.video.scale, Scale::WholeRows);
        game.front.set(Field::Scale, "Cropped");
        assert_eq!(game.front.video.scale, Scale::CroppedBase);
        game.save(false).unwrap();
        assert_eq!(open("b").front.video.scale, Scale::CroppedBase);
        game.front = Frontend::default();
        game.save(true).unwrap();
        assert_eq!(open("a").front.video.scale, Scale::Fit);
        assert_eq!(open("b").front.video.scale, Scale::CroppedBase);
    }
}
