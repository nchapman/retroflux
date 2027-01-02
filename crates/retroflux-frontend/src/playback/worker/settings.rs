//! Keep option files and live core choices on the worker.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::settings::{
    CoreOption, CoreOptionCategory, DiscStatus, Edit, Field, Frontend, InputDescriptor,
    MenuPreferences, Snapshot,
};
use retroflux_core::Geometry;
use retroflux_input::{LiveInput, PLAYERS};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_player::Player;
use retroflux_runtime::{OptionFile, SaveFolders};

type Choices = BTreeMap<String, String>;

/// Why the worker might need a new settings snapshot. Replies are still FIFO.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Reply,
    Frontend,
    Options,
    Advance,
    Pause,
    Invalidate,
}

fn pads_changed(old: &Frontend, next: &Frontend) -> bool {
    old.pads != next.pads || old.stick_dpad != next.stick_dpad
}

fn core_option(option: &retroflux_libretro::CoreOption) -> CoreOption {
    CoreOption {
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
    }
}

fn advance_changed(
    current: &Snapshot,
    geometry: Option<Geometry>,
    options: &[retroflux_libretro::CoreOption],
) -> bool {
    current.geometry != geometry
        || current
            .options
            .iter()
            .map(|o| (&o.key, &o.value, o.visible))
            .ne(options.iter().map(|o| (&o.key, &o.value, o.visible)))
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

fn core_defaults(name: &str, hardware_contexts: bool, base: &mut Choices) {
    let (key, value) = match name {
        // Skip the eight-second overlay before resume, not game warnings.
        "MAME 2003-Plus" => ("mame2003-plus_skip_disclaimer", "enabled"),
        // ParaLLEl N64 2202200d, libretro/libretro.c:3391,4458,4617:
        // the default GPU plugin fails to load without a context.
        "ParaLLEl N64" if !hardware_contexts => ("parallel-n64-gfxplugin", "angrylion"),
        _ => return,
    };
    base.entry(key.into()).or_insert_with(|| value.into());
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
        // SDK a7e2fc8 loader.rs:18: libretro hardware contexts are independent
        // of the display GPU used to composite menus and software frames.
        let hardware_contexts = cfg!(any(target_os = "linux", target_os = "macos"));
        core_defaults(name, hardware_contexts, &mut base);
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

    pub(super) fn commit(
        &self,
        current: &mut Arc<Snapshot>,
        change: Change,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<(), CoreError> {
        match change {
            Change::Reply => return Ok(()),
            Change::Frontend if current.front == self.front => return Ok(()),
            // A manual step stays in the menu. The core may have changed
            // visibility or corrected a selection without changing geometry.
            Change::Advance => {
                let geometry = player.mode().map(|mode| mode.geometry);
                if !advance_changed(current, geometry, session.options()) {
                    return Ok(());
                }
            }
            Change::Options => {
                // RetroArch 4e43908, runloop.c:3002-3034,4368-4405: visibility
                // and geometry are independent of the requested option value.
                // Even a reapplication can change the retained image's rotation.
                session.refresh_option_visibility(&mut player.host(&mut super::Discard, input))?;
                if let Some(mode) = player.mode() {
                    player
                        .video_sink_mut()
                        .publish(mode.geometry)
                        .map_err(CoreError::Callback)?;
                }
            }
            Change::Frontend | Change::Pause | Change::Invalidate => (),
        }
        let next = self.snapshot(session, player)?;
        if pads_changed(&current.front, &next.front) {
            next.front.apply_pads(input);
        }
        *current = next;
        Ok(())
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
            options: session.options().iter().map(core_option).collect(),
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

    fn save_edit(&mut self, game: bool) -> &'static str {
        if let Err(error) = self.save(game) {
            retroflux_core::log!("Saving preferences: {error}");
            return "Could not apply changes";
        }
        if game {
            "Saved for game"
        } else {
            "Saved for system"
        }
    }

    pub fn edit(
        &mut self,
        edit: Edit,
        session: &mut LibretroSession,
    ) -> Result<(Change, &'static str), CoreError> {
        Ok(match edit {
            Edit::Set(Field::Core(key), value) => {
                match session.set_option(&key, &value) {
                    Ok(()) => (),
                    Err(CoreError::Option { .. }) => {
                        return Ok((Change::Reply, "Could not apply changes"));
                    }
                    Err(error) => return Err(error),
                }
                self.core.insert(key, value);
                (Change::Options, "")
            }
            Edit::Set(Field::Pad(port, _) | Field::StickDpad(port), _) if port >= PLAYERS => {
                (Change::Reply, "Invalid port")
            }
            Edit::Set(Field::Shortcut(i), _) if i >= self.front.shortcuts.buttons.len() => {
                (Change::Reply, "Invalid shortcut")
            }
            Edit::Set(field, value) => {
                self.front.set(field, &value);
                (Change::Frontend, "")
            }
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
                (Change::Options, "Defaults restored for this session")
            }
            Edit::Save { game } => (Change::Reply, self.save_edit(game)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_video::Scale;

    #[test]
    fn frontend_changes_only_rebind_pads_for_mapping_or_stick_edits() {
        let old = Frontend::default();
        for (field, value, rebind) in [
            (Field::Aspect, "Base", false),
            (Field::Scale, "IntegerPixels", false),
            (Field::Sound, "false", false),
            (Field::Fast, "4", false),
            (Field::Menu, "true", false),
            (Field::Shortcut(0), "B", false),
            (Field::Pad(1, retroflux_input::Button::A), "B", true),
            (Field::StickDpad(1), "Left", true),
        ] {
            let mut next = old.clone();
            next.set(field.clone(), value);
            assert!(old != next, "{field:?}");
            assert_eq!(pads_changed(&old, &next), rebind, "{field:?}");
            let mut repeated = next.clone();
            repeated.set(field.clone(), value);
            assert!(next == repeated, "{field:?}");
        }
    }

    #[test]
    fn manual_steps_notice_geometry_and_hidden_options_without_a_pause() {
        let mut options = [retroflux_libretro::CoreOption {
            key: "stride".into(),
            description: "Stride".into(),
            info: None,
            category: None,
            description_categorized: None,
            info_categorized: None,
            values: vec!["1".into(), "2".into()],
            labels: vec![None, None],
            default: "1".into(),
            value: "1".into(),
            visible: false,
        }];
        let geometry = Geometry {
            width: 16,
            height: 8,
            aspect_ratio: None,
        };
        let current = Snapshot {
            geometry: Some(geometry),
            disc: None,
            front: Frontend::default(),
            game: true,
            options: options.iter().map(core_option).collect(),
            categories: vec![],
            descriptors: vec![],
        };
        assert!(!advance_changed(&current, Some(geometry), &options));
        assert!(advance_changed(
            &current,
            Some(Geometry {
                width: 8,
                ..geometry
            }),
            &options
        ));
        assert!(advance_changed(&current, Some(geometry), &[]));
        options[0].visible = true;
        assert!(advance_changed(&current, Some(geometry), &options));
        options[0].visible = false;
        options[0].value = "2".into();
        assert!(advance_changed(&current, Some(geometry), &options));
    }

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
        assert_eq!(settings.save_edit(true), "Could not apply changes");
        std::fs::remove_file(&settings.directory).unwrap();
        assert_eq!(settings.save_edit(true), "Saved for game");
        assert_eq!(open().front.fast, 4);
    }

    #[test]
    fn software_only_drivers_default_to_angrylion_without_replacing_user_options() {
        let key = "parallel-n64-gfxplugin";
        let mut base = Choices::new();
        core_defaults("ParaLLEl N64", true, &mut base);
        assert!(base.is_empty());
        core_defaults("ParaLLEl N64", false, &mut base);
        assert_eq!(base[key], "angrylion");
        base.insert(key.into(), "gliden64".into());
        core_defaults("ParaLLEl N64", false, &mut base);
        assert_eq!(base[key], "gliden64");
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
