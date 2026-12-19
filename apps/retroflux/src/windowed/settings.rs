//! The session owner applies menu edits between frames. The display gets owned
//! metadata, never a live session, preference file or borrowed C string.

use std::collections::BTreeMap;
use std::sync::Arc;

use retroflux_input::{Button, LiveInput, PLAYERS};
use retroflux_libretro::{
    CoreOption, CoreOptionCategory, DiscStatus, InputDescriptor, LibretroSession,
};
use retroflux_video::{PassSize, Presenter, Scale, ShaderPass};

use super::{AppResult, Command, Host, KeyCode, Transport};
use crate::options::MenuPreferences;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    Set(Field, String),
    Save { game: bool },
    Restore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Scale,
    Effect,
    Sound,
    Fast,
    Pad(usize, Button),
    Menu,
    Shortcut(usize),
    Core(String),
}

pub(super) const SHORTCUTS: [(&str, Command); 6] = [
    ("Save State", Command::Save),
    ("Load State", Command::Load),
    ("Previous Slot", Command::Slot(false)),
    ("Next Slot", Command::Slot(true)),
    ("Fast Forward", Command::ToggleFast),
    ("Mute", Command::Mute),
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Shortcuts {
    pub start_select: bool,
    pub buttons: [Option<Button>; SHORTCUTS.len()],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Video {
    pub scale: Scale,
    // None preserves the command-line shader chain.
    pub scanlines: Option<bool>,
}

impl Video {
    pub fn apply(self, presenter: &mut Presenter, previous: Option<Self>) -> AppResult<()> {
        presenter.set_scale(self.scale);
        self.apply_effect(previous, |passes| presenter.set_shader_passes(passes))
    }

    fn apply_effect(
        self,
        previous: Option<Self>,
        mut install: impl FnMut(&[ShaderPass<'_>]) -> AppResult<()>,
    ) -> AppResult<()> {
        if let Some(enabled) = self.scanlines
            && previous.and_then(|v| v.scanlines) != Some(enabled)
        {
            let passes = [ShaderPass {
                size: PassSize::Viewport,
                wgsl: include_str!("../../../../examples/shaders/scanlines.wgsl"),
            }];
            if enabled && let Err(error) = install(&passes) {
                // A rejected chain leaves the old one installed. It might
                // belong to the previous game in the shared window.
                install(&[])?;
                return Err(error);
            }
            if !enabled {
                install(&[])?;
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Frontend {
    pub video: Video,
    pub sound: Option<bool>,
    pub fast: u8,
    pub pads: [[Option<Button>; 16]; PLAYERS],
    pub shortcuts: Shortcuts,
}

pub(super) fn button_name(button: Option<Button>) -> String {
    match button {
        None => "None".into(),
        Some(Button::L) => "L1".into(),
        Some(Button::R) => "R1".into(),
        Some(other) => format!("{other:?}"),
    }
}

fn parse_button(value: &str) -> Option<Button> {
    match value {
        "L1" => Some(Button::L),
        "R1" => Some(Button::R),
        _ => value.parse().ok(),
    }
}

// Choosing an occupied button trades the two bindings. In particular, swapping
// A/B shouldn't require clearing one of them and remembering its old value.
fn assign(map: &mut [Option<Button>], index: usize, source: Option<Button>) {
    if source.is_some()
        && let Some(i) = map.iter().position(|old| *old == source)
    {
        map.swap(i, index);
    } else {
        map[index] = source;
    }
}

impl Frontend {
    fn fields(&self) -> Vec<(String, Field, String)> {
        let mut fields = vec![
            (
                "scale".into(),
                Field::Scale,
                if self.video.scale == Scale::Integer {
                    "Integer"
                } else {
                    "Aspect"
                }
                .into(),
            ),
            ("fast".into(), Field::Fast, self.fast.to_string()),
            (
                "menu".into(),
                Field::Menu,
                self.shortcuts.start_select.to_string(),
            ),
        ];
        if let Some(enabled) = self.video.scanlines {
            fields.push(("scanlines".into(), Field::Effect, enabled.to_string()));
        }
        if let Some(enabled) = self.sound {
            fields.push(("sound".into(), Field::Sound, enabled.to_string()));
        }
        for (port, pad) in self.pads.iter().enumerate() {
            for target in Button::ALL {
                fields.push((
                    format!("pad{}.{}", port + 1, button_name(Some(target))),
                    Field::Pad(port, target),
                    button_name(pad[target as usize]),
                ));
            }
        }
        for (i, (label, _)) in SHORTCUTS.iter().enumerate() {
            fields.push((
                format!("shortcut.{label}"),
                Field::Shortcut(i),
                button_name(self.shortcuts.buttons[i]),
            ));
        }
        fields
    }

    fn set(&mut self, field: Field, value: &str) {
        match field {
            Field::Scale => {
                self.video.scale = if value == "Integer" {
                    Scale::Integer
                } else {
                    Scale::Fit
                }
            }
            Field::Effect => self.video.scanlines = Some(value == "true"),
            Field::Sound => self.sound = Some(value == "true"),
            Field::Fast => {
                self.fast = match value {
                    "2" => 2,
                    "4" => 4,
                    "8" => 8,
                    _ => 0,
                }
            }
            Field::Menu => self.shortcuts.start_select = value == "true",
            Field::Pad(port, target) => {
                assign(&mut self.pads[port], target as usize, parse_button(value))
            }
            Field::Shortcut(i) => assign(
                &mut self.shortcuts.buttons,
                i,
                parse_button(value).filter(|b| !matches!(b, Button::Select | Button::Start)),
            ),
            Field::Core(_) => unreachable!(),
        }
    }

    fn load(&mut self, saved: &BTreeMap<String, String>) {
        for (name, field, _) in self.fields() {
            if let Some(value) = saved.get(&name) {
                self.set(field, value);
            }
        }
    }

    pub fn apply(&self, input: &mut LiveInput<KeyCode>, transport: &mut Transport) {
        for (port, pad) in self.pads.iter().enumerate() {
            for target in Button::ALL {
                input.bind_pad(port, target, pad[target as usize]);
            }
        }
        transport.muted = self.sound == Some(false);
        transport.fast_ratio = f32::from(self.fast);
    }
}

pub(super) struct Snapshot {
    pub disc: Option<DiscStatus>,
    pub front: Frontend,
    pub game: bool,
    pub options: Vec<CoreOption>,
    pub categories: Vec<CoreOptionCategory>,
    pub descriptors: Vec<InputDescriptor>,
}

impl Snapshot {
    pub fn disc_picker(&self) -> Option<DiscStatus> {
        self.disc
            .filter(|d| d.count > 1 || (d.count == 1 && d.current.is_none()))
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
        args: &clap::ArgMatches,
        input: &LiveInput<KeyCode>,
    ) -> Self {
        let defaults = Frontend {
            video: Video {
                scale: if args.get_flag("integer-scale") {
                    Scale::Integer
                } else {
                    Scale::Fit
                },
                scanlines: (!args.contains_id("shader")).then_some(false),
            },
            sound: (!args.get_flag("mute")).then_some(true),
            fast: 0,
            pads: std::array::from_fn(|port| *input.pad_bindings(port)),
            shortcuts: Shortcuts::default(),
        };
        files.frontend_defaults = defaults
            .fields()
            .into_iter()
            .map(|(name, _, value)| (name, value))
            .collect();
        let mut front = defaults.clone();
        front.load(&files.frontend);
        if args.get_flag("integer-scale") {
            front.video.scale = Scale::Integer;
        }
        Self {
            core: files.core.clone(),
            files,
            defaults,
            front,
        }
    }

    pub fn disable_effect(&mut self) {
        self.front.video.scanlines = None;
        self.defaults.video.scanlines = None;
    }

    pub fn snapshot(&self, session: &mut LibretroSession) -> AppResult<Arc<Snapshot>> {
        Ok(Arc::new(Snapshot {
            disc: session.disc_status()?,
            front: self.front.clone(),
            game: self.files.has_game(),
            options: session.options().to_vec(),
            categories: session.option_categories().to_vec(),
            descriptors: session.input_descriptors().to_vec(),
        }))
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

    pub fn edit(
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
    use super::*;
    use crate::options::Preferences;
    use retroflux_runtime::OptionFile;

    #[test]
    fn failed_effect_clears_the_shared_chain_before_reporting_the_error() {
        let video = Video {
            scale: Scale::Fit,
            scanlines: Some(true),
        };
        let mut attempts = vec![];
        let result = video.apply_effect(None, |passes| {
            attempts.push(passes.len());
            if passes.is_empty() {
                Ok(())
            } else {
                Err("unsupported pass".into())
            }
        });
        assert!(result.is_err());
        assert_eq!(attempts, [1, 0]);
    }

    #[test]
    fn saving_one_game_does_not_pin_unrelated_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let args =
            crate::cli().get_matches_from(["retroflux", "run", "--game-menu", "--core", "example"]);
        let args = args.subcommand_matches("run").unwrap();
        let mut input = crate::controls::input(args);
        let open = |game: &str| {
            let file = OptionFile::open(dir.path(), dir.path()).unwrap();
            let (prefs, _) = Preferences::load(
                file,
                Some(std::path::Path::new(game)),
                args,
                &BTreeMap::new(),
            )
            .unwrap();
            Settings::new(prefs.menu.unwrap(), args, &input)
        };
        let mut game = open("first");
        game.front.set(Field::Pad(0, Button::A), "B");
        game.front.set(Field::Shortcut(0), "L1");
        game.save(true).unwrap();
        let mut system = open("second");
        system.front.set(Field::Fast, "4");
        system.save(false).unwrap();
        let first = open("first");
        let mut transport = Transport::default();
        first.front.apply(&mut input, &mut transport);
        assert_eq!(input.pad_bindings(0)[Button::B as usize], Some(Button::A));
        assert_eq!(input.pad_bindings(0)[Button::A as usize], Some(Button::B));
        assert_eq!(first.front.shortcuts.buttons[0], Some(Button::L));
        assert_eq!(transport.fast_ratio, 4.0);
    }
}
