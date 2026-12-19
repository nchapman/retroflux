//! Translate static SDK declarations into the same owned metadata as desktop.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use retroflux_core::Device;
use retroflux_frontend::settings::{
    CoreOption, CoreOptionCategory, Edit, Field, Frontend, InputDescriptor, MenuPreferences,
    Snapshot,
};
use retroflux_input::PLAYERS;
use retroflux_runtime::OptionFile;
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession};

type Choices = BTreeMap<String, String>;

pub(super) struct Settings {
    directory: PathBuf,
    files: MenuPreferences,
    defaults: Frontend,
    core: Choices,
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
    pub fn load<E: Emulator>(
        path: &Path,
        saves: &Path,
        bytes: &[u8],
    ) -> Result<(Self, NativeSession<E>), CoreError> {
        // Native cores have no library path. Namespace by the compiled-in core
        // name and use the stable saves root, not the cartridge, as identity.
        let directory = saves.join(E::INFO.name);
        let file = OptionFile::open(&directory, saves)?.open_menu()?;
        let mut files = MenuPreferences::open(file, Some(path), Choices::new())?;
        let defaults = Frontend::default();
        files.frontend_defaults = fields(&defaults);
        let mut front = defaults.clone();
        front.load(&files.frontend);
        let mut core = files.core.clone();
        // Stale keys or removed choices from an older build must not prevent boot.
        core.retain(|key, value| valid::<E>(key, value));
        let choices: Vec<_> = core.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let session = NativeSession::load_with_options(Content::Bytes(bytes), &choices)?;
        Ok((
            Self {
                directory,
                files,
                defaults,
                core,
                front,
            },
            session,
        ))
    }

    pub fn snapshot<E: Emulator>(&self) -> Arc<Snapshot> {
        let text = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let options = E::OPTIONS
            .iter()
            .map(|o| {
                let meta = E::OPTION_METADATA.iter().find(|m| m.key == o.key);
                CoreOption {
                    key: o.key.into(),
                    description: o.description.into(),
                    description_categorized: None,
                    info_categorized: None,
                    info: meta.and_then(|m| text(m.info)),
                    category: meta.and_then(|m| text(m.category)),
                    values: o.values.iter().map(|v| (*v).into()).collect(),
                    labels: (0..o.values.len())
                        .map(|i| {
                            meta.and_then(|m| m.labels.get(i))
                                .and_then(|label| text(label))
                        })
                        .collect(),
                    default: o.default.into(),
                    value: self
                        .core
                        .get(o.key)
                        .cloned()
                        .unwrap_or_else(|| o.default.into()),
                    visible: true,
                }
            })
            .collect();
        let categories = E::OPTION_CATEGORIES
            .iter()
            .map(|c| CoreOptionCategory {
                key: c.key.into(),
                description: c.description.into(),
                info: text(c.info),
            })
            .collect();
        let descriptors = E::INPUT_DESCRIPTORS
            .iter()
            .map(|d| InputDescriptor {
                port: d.port,
                // Device IDs in the shared frontend descriptor format.
                device: match d.control.device {
                    Device::Joypad => 1,
                    Device::Mouse => 2,
                    Device::Keyboard => 3,
                    Device::LightGun => 4,
                    Device::Analog => 5,
                    Device::Pointer => 6,
                },
                index: d.control.index,
                id: d.control.id,
                description: d.description.into(),
            })
            .collect();
        Arc::new(Snapshot {
            front: self.front.clone(),
            game: self.files.has_game(),
            options,
            categories,
            descriptors,
            disc: None,
        })
    }

    pub fn disable_effect(&mut self) {
        self.front.video.scanlines = None;
        self.defaults.video.scanlines = None;
    }

    pub fn edit<E: Emulator>(
        &mut self,
        edit: Edit,
        session: &mut NativeSession<E>,
    ) -> Result<String, CoreError> {
        match edit {
            Edit::Set(Field::Core(key), value) => {
                if !valid::<E>(&key, &value) {
                    return Ok("Could not apply changes".into());
                }
                if E::STARTUP_ONLY_OPTIONS.contains(&key.as_str()) {
                    self.core.insert(key, value);
                    return Ok("Save and reload to apply".into());
                }
                session.set_option(&key, &value)?;
                self.core.insert(key, value);
            }
            Edit::Set(Field::Pad(port, _), _) if port >= PLAYERS => {
                return Ok("Invalid port".into());
            }
            Edit::Set(Field::Shortcut(i), _) if i >= self.front.shortcuts.buttons.len() => {
                return Ok("Invalid shortcut".into());
            }
            Edit::Set(field, value) => self.front.set(field, &value),
            Edit::Restore => {
                for o in E::OPTIONS {
                    if !E::STARTUP_ONLY_OPTIONS.contains(&o.key)
                        && self.core.get(o.key).is_some_and(|v| v != o.default)
                    {
                        session.set_option(o.key, o.default)?;
                    }
                }
                self.core.clear();
                self.front = self.defaults.clone();
                return Ok("Defaults restored for this session".into());
            }
            Edit::Save { game } => {
                if let Err(error) = std::fs::create_dir_all(&self.directory)
                    .and_then(|()| self.files.save(game, &fields(&self.front), &self.core))
                {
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

fn valid<E: Emulator>(key: &str, value: &str) -> bool {
    E::OPTIONS
        .iter()
        .any(|o| o.key == key && o.values.contains(&value))
}
