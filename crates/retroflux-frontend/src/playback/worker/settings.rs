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
use retroflux_runtime::OptionFile;

type Choices = BTreeMap<String, String>;

pub struct Settings {
    directory: PathBuf,
    files: MenuPreferences,
    defaults: Frontend,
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
        saves: &Path,
        library: Option<&Path>,
        external_shader: bool,
    ) -> std::io::Result<Self> {
        // Desktop keys both CLI defaults and menu overrides by resolved
        // library path in Saves. Managed installs use the saves root as the
        // identity and a separate directory for each core name.
        let directory = if library.is_some() {
            saves.to_owned()
        } else if Path::new(name).file_name() == Some(name.as_ref()) {
            saves.join(name)
        } else {
            saves.join(blake3::hash(name.as_bytes()).to_hex().as_str())
        };
        let file = OptionFile::open(&directory, library.unwrap_or(saves))?;
        let base = if library.is_some() {
            file.values().clone()
        } else {
            Choices::new()
        };
        let mut files = MenuPreferences::open(file.open_menu()?, Some(path), base)?;
        let mut defaults = Frontend::default();
        if external_shader {
            // Neither saved preferences nor Restore Defaults may replace the host shader.
            defaults.video.scanlines = None;
        }
        files.frontend_defaults = fields(&defaults);
        let mut front = defaults.clone();
        front.load(&files.frontend);
        let core = files.core.clone();
        Ok(Self {
            directory,
            files,
            defaults,
            core,
            front,
        })
    }

    pub fn snapshot(&self, session: &mut LibretroSession) -> Result<Arc<Snapshot>, CoreError> {
        Ok(Arc::new(Snapshot {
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

    pub fn disable_effect(&mut self) {
        self.front.video.scanlines = None;
        self.defaults.video.scanlines = None;
    }

    fn save(&mut self, game: bool) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        self.files.save(game, &fields(&self.front), &self.core)
    }

    pub fn edit(
        &mut self,
        edit: Edit,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<String, CoreError> {
        match edit {
            Edit::Set(Field::Core(key), value) => {
                match session.set_option(&key, &value) {
                    Ok(()) => (),
                    Err(CoreError::Option { .. }) => return Ok("Could not apply changes".into()),
                    Err(error) => return Err(error),
                }
                self.core.insert(key, value);
                session.refresh_option_visibility(host)?;
            }
            Edit::Set(Field::Pad(port, _) | Field::StickDpad(port), _) if port >= PLAYERS => {
                return Ok("Invalid port".into());
            }
            Edit::Set(Field::Shortcut(i), _) if i >= self.front.shortcuts.buttons.len() => {
                return Ok("Invalid shortcut".into());
            }
            Edit::Set(field, value) => self.front.set(field, &value),
            Edit::Restore => {
                self.core = self.files.defaults();
                self.front = self.defaults.clone();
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
                return Ok("Defaults restored for this session".into());
            }
            Edit::Save { game } => {
                if let Err(error) = self.save(game) {
                    eprintln!("Saving preferences: {error}");
                    return Ok("Could not apply changes".into());
                }
                return Ok(if game {
                    "Saved for game"
                } else {
                    "Saved for system"
                }
                .into());
            }
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_external_shader_save(for_game: bool) {
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("core.so");
        std::fs::write(&library, []).unwrap();
        let game = root.path().join("game.pulse");
        let other = root.path().join("other.pulse");
        let open = |path: &Path, shader| {
            Settings::open("Pulse", path, root.path(), Some(&library), shader).unwrap()
        };
        let mut settings = open(&game, false);
        settings.front.video.scanlines = Some(true);
        settings.save(false).unwrap();
        settings.front.video.scanlines = Some(false);
        settings.save(true).unwrap();

        let check_saved = |fast| {
            let current = open(&game, false).front;
            assert_eq!(current.fast, fast);
            assert_eq!(current.video.scanlines, Some(false));
            assert_eq!(open(&other, false).front.video.scanlines, Some(true));
        };
        let mut preset = open(&game, true);
        assert_eq!(preset.front.video.scanlines, None);
        preset.front.fast = 4;
        preset.save(for_game).unwrap();
        check_saved(4);

        // Restore Defaults while the external shader still owns video.
        preset.front = preset.defaults.clone();
        assert_eq!(preset.front.video.scanlines, None);
        preset.save(for_game).unwrap();
        check_saved(0);
    }

    #[test]
    fn external_shader_game_save_preserves_scanline_overrides() {
        check_external_shader_save(true);
    }

    #[test]
    fn external_shader_system_save_preserves_scanline_overrides() {
        check_external_shader_save(false);
    }
}
