//! Apply menu edits to the desktop session between frames.

use std::collections::BTreeMap;
use std::sync::Arc;

use retroflux_frontend::settings::{
    CoreOption, CoreOptionCategory, DiscStatus, Frontend, InputDescriptor, MenuPreferences,
};
pub(super) use retroflux_frontend::settings::{Edit, Field, Snapshot, Video};
use retroflux_input::LiveInput;
use retroflux_libretro::LibretroSession;
use retroflux_video::Scale;

use super::{AppResult, Host, KeyCode, Transport};

/// Only the worker touches the session. The UI receives owned snapshots.
pub(super) trait SessionMenu<S> {
    fn front(&mut self) -> &mut Frontend;
    fn disable_effect(&mut self);
    fn snapshot(&self, session: &mut S) -> AppResult<Arc<Snapshot>>;
    fn edit(&mut self, edit: Edit, session: &mut S, host: &mut Host<'_>) -> AppResult<String>;

    fn apply(&mut self, input: &mut LiveInput<KeyCode>, transport: &mut Transport) {
        let front = self.front();
        front.apply_pads(input);
        transport.muted = front.sound == Some(false);
        transport.fast_ratio = f32::from(front.fast);
    }
}

pub(super) struct Settings {
    files: MenuPreferences,
    defaults: Frontend,
    pub front: Frontend,
    core: BTreeMap<String, String>,
}

impl Settings {
    pub fn new(
        mut files: MenuPreferences,
        args: &crate::config::LaunchConfig,
        input: &LiveInput<KeyCode>,
    ) -> Self {
        let defaults = Frontend {
            video: Video {
                scale: args.scale,
                scanlines: args.shaders.is_empty().then_some(false),
            },
            sound: (!args.audio.mute).then_some(true),
            pads: std::array::from_fn(|port| *input.pad_bindings(port)),
            ..Frontend::default()
        };
        files.frontend_defaults = defaults
            .fields()
            .into_iter()
            .map(|(name, _, value)| (name, value))
            .collect();
        let mut front = defaults.clone();
        front.load(&files.frontend);
        if args.scale == Scale::Integer {
            front.video.scale = Scale::Integer;
        }
        Self {
            core: files.core.clone(),
            files,
            defaults,
            front,
        }
    }

    fn save(&mut self, game: bool) -> AppResult<()> {
        let front = self
            .front
            .fields()
            .into_iter()
            .map(|(name, _, value)| (name, value))
            .collect();
        self.files.save(game, &front, &self.core)?;
        Ok(())
    }
}

impl SessionMenu<LibretroSession> for Settings {
    fn front(&mut self) -> &mut Frontend {
        &mut self.front
    }

    fn disable_effect(&mut self) {
        self.front.video.scanlines = None;
        self.defaults.video.scanlines = None;
    }

    fn snapshot(&self, session: &mut LibretroSession) -> AppResult<Arc<Snapshot>> {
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

    fn edit(
        &mut self,
        edit: Edit,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> AppResult<String> {
        match edit {
            Edit::Set(Field::Core(key), value) => {
                session.set_option(&key, &value)?;
                self.core.insert(key, value);
                session.refresh_option_visibility(host)?;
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
                self.save(game)?;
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
    mod edits;
    use super::*;
    use crate::options::Preferences;
    use retroflux_input::Button;
    use retroflux_runtime::OptionFile;

    #[test]
    fn saving_one_game_does_not_pin_unrelated_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let mut input = crate::controls::input(&Default::default());
        let open = |game: &str| {
            let args = crate::config::test_config(&["--game-menu", game]);
            let file = OptionFile::open(dir.path(), dir.path()).unwrap();
            let (prefs, _) = Preferences::load(file, &args).unwrap();
            Settings::new(prefs.menu.unwrap(), &args, &input)
        };
        let mut game = open("first");
        game.front.set(Field::Pad(0, Button::A), "B");
        game.front.set(Field::Shortcut(0), "L1");
        game.save(true).unwrap();
        let mut system = open("second");
        system.front.set(Field::Fast, "4");
        system.save(false).unwrap();
        let mut first = open("first");
        let mut transport = Transport::default();
        first.apply(&mut input, &mut transport);
        assert_eq!(input.pad_bindings(0)[Button::B as usize], Some(Button::A));
        assert_eq!(input.pad_bindings(0)[Button::A as usize], Some(Button::B));
        assert_eq!(first.front.shortcuts.buttons[0], Some(Button::L));
        assert_eq!(transport.fast_ratio, 4.0);
    }
}
