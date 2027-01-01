//! The session owner applies menu edits between frames. The display gets owned
//! metadata, never a live session, preference file or borrowed C string.

use std::collections::BTreeMap;
use std::hash::Hash;

use retroflux_input::{Button, LiveInput, PLAYERS, StickDpad};
use retroflux_video::Scale;

use crate::Command;

mod preferences;
pub use preferences::MenuPreferences;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Set(Field, String),
    Save { game: bool },
    Restore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Aspect,
    Scale,
    Sound,
    Fast,
    Pad(usize, Button),
    StickDpad(usize),
    Menu,
    Shortcut(usize),
    Core(String),
}

pub const SHORTCUTS: [(&str, Command); 6] = [
    ("Save State", Command::Save),
    ("Load State", Command::Load),
    ("Previous Slot", Command::Slot(false)),
    ("Next Slot", Command::Slot(true)),
    ("Fast Forward", Command::ToggleFast),
    ("Mute", Command::Mute),
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Shortcuts {
    pub start_select: bool,
    pub buttons: [Option<Button>; SHORTCUTS.len()],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Video {
    pub scale: Scale,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Frontend {
    pub video: Video,
    /// Remember the selected shape even when scaling locks the aspect.
    pub base_grid: bool,
    pub sound: Option<bool>,
    pub fast: u8,
    pub pads: [[Option<Button>; 16]; PLAYERS],
    pub stick_dpad: [StickDpad; PLAYERS],
    pub shortcuts: Shortcuts,
}

impl Default for Frontend {
    fn default() -> Self {
        Self {
            video: Video { scale: Scale::Fit },
            base_grid: false,
            sound: Some(true),
            fast: 0,
            pads: [Button::ALL.map(Some); PLAYERS],
            stick_dpad: Default::default(),
            shortcuts: Shortcuts::default(),
        }
    }
}

pub fn button_name(button: Option<Button>) -> String {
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

pub(crate) const STICK_MODES: [(StickDpad, &str); 5] = [
    (StickDpad::Off, "Off"),
    (StickDpad::Left, "Left"),
    (StickDpad::Right, "Right"),
    (StickDpad::ForceLeft, "Left (forced)"),
    (StickDpad::ForceRight, "Right (forced)"),
];

// Scale, serialized value, picker label. Old files used Integer for whole rows.
pub(crate) const SCALE_MODES: [(Scale, &str, &str); 6] = [
    (Scale::Fit, "Fit", "Fit"),
    (Scale::Native, "Native", "Native"),
    (Scale::Integer, "IntegerPixels", "Integer"),
    (Scale::Cropped, "Cropped", "Cropped"),
    (Scale::Fullscreen, "Fullscreen", "Fullscreen"),
    (Scale::WholeRows, "Integer", "Whole rows"),
];

impl Frontend {
    pub(crate) fn stick_mode(&self, port: usize) -> &'static str {
        STICK_MODES
            .iter()
            .find(|(mode, _)| *mode == self.stick_dpad[port])
            .unwrap()
            .1
    }

    // The presenter has one combined scale. Split it back into the two menu
    // choices, consulting the remembered shape only for modes that lock it.
    fn video_choices(&self) -> (Scale, bool) {
        match self.video.scale {
            Scale::FitBase => (Scale::Fit, true),
            Scale::CroppedBase => (Scale::Cropped, true),
            scale @ (Scale::Fit | Scale::Cropped) => (scale, false),
            scale => (scale, self.base_grid),
        }
    }

    pub(crate) fn aspect(&self) -> &'static str {
        if self.video_choices().1 {
            "Base"
        } else {
            "Core"
        }
    }

    pub(crate) fn scaling(&self) -> &'static str {
        let (scale, _) = self.video_choices();
        SCALE_MODES
            .iter()
            .find(|(mode, _, _)| *mode == scale)
            .unwrap()
            .1
    }

    fn set_video(&mut self, scale: Scale, base_grid: bool) {
        self.base_grid = base_grid;
        self.video.scale = match scale {
            Scale::Fit if base_grid => Scale::FitBase,
            Scale::Cropped if base_grid => Scale::CroppedBase,
            scale => scale,
        };
    }

    /// Preference keys, editable fields and serialized values. Unavailable
    /// settings are omitted.
    pub fn fields(&self) -> Vec<(String, Field, String)> {
        let mut fields = vec![
            ("aspect".into(), Field::Aspect, self.aspect().into()),
            ("scale".into(), Field::Scale, self.scaling().into()),
            ("fast".into(), Field::Fast, self.fast.to_string()),
            (
                "menu".into(),
                Field::Menu,
                self.shortcuts.start_select.to_string(),
            ),
        ];
        if let Some(enabled) = self.sound {
            fields.push(("sound".into(), Field::Sound, enabled.to_string()));
        }
        for (port, pad) in self.pads.iter().enumerate() {
            fields.push((
                format!("pad{}.stick_dpad", port + 1),
                Field::StickDpad(port),
                self.stick_mode(port).into(),
            ));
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

    /// Apply a frontend field from [`Self::fields`]. The session owner must
    /// handle [`Field::Core`] directly.
    pub fn set(&mut self, field: Field, value: &str) {
        match field {
            Field::Aspect => self.set_video(self.video_choices().0, value == "Base"),
            Field::Scale => {
                let scale = SCALE_MODES
                    .iter()
                    .find(|(_, key, _)| *key == value)
                    .map_or(Scale::Fit, |(mode, _, _)| *mode);
                self.set_video(scale, self.video_choices().1);
            }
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
            Field::StickDpad(port) => {
                self.stick_dpad[port] = STICK_MODES
                    .iter()
                    .find(|(_, label)| *label == value)
                    .map_or(StickDpad::Off, |(mode, _)| *mode);
            }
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

    pub fn load(&mut self, saved: &BTreeMap<String, String>) {
        for (name, field, _) in self.fields() {
            if let Some(value) = saved.get(&name) {
                self.set(field, value);
            }
        }
    }

    pub fn apply_pads<K: Eq + Hash>(&self, input: &mut LiveInput<K>) {
        for (port, pad) in self.pads.iter().enumerate() {
            input.set_stick_dpad(port, self.stick_dpad[port]);
            for target in Button::ALL {
                let source = pad[target as usize];
                if input.pad_bindings(port)[target as usize] != source {
                    input.bind_pad(port, target, source);
                }
            }
        }
    }
}

/// Owned core metadata and current selection. Values, not labels, are serialized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOption {
    pub key: String,
    pub description: String,
    pub info: Option<String>,
    /// Key of a registered category, if any.
    pub category: Option<String>,
    /// Optional shorter text for use inside the category.
    pub description_categorized: Option<String>,
    pub info_categorized: Option<String>,
    pub values: Vec<String>,
    /// Parallel to `values`; a missing label means to display the value itself.
    pub labels: Vec<Option<String>>,
    pub default: String,
    pub value: String,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOptionCategory {
    pub key: String,
    pub description: String,
    pub info: Option<String>,
}

/// Core-provided label for one control. Device and control IDs are raw ABI values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDescriptor {
    pub port: u32,
    pub device: u32,
    pub index: u32,
    pub id: u32,
    pub description: String,
}

/// Available images in a loaded core's drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscStatus {
    /// Zero-based mounted image, absent when the tray is open or empty.
    pub current: Option<u32>,
    pub count: u32,
}

pub struct Snapshot {
    pub geometry: Option<retroflux_core::Geometry>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_remaps_apply_to_every_port_without_platform_keys() {
        let mut front = Frontend::default();
        assert_eq!(front.video.scale, Scale::Fit);
        assert_eq!(front.sound, Some(true));
        let mut input = LiveInput::<()>::new(Default::default());
        for port in 0..PLAYERS {
            assert_eq!(front.pads[port], *input.pad_bindings(port));
        }
        front.set(Field::Pad(PLAYERS - 1, Button::A), "B");
        front.set(Field::Pad(0, Button::L), "None");
        front.set(Field::StickDpad(1), "Right (forced)");
        let saved = front
            .fields()
            .into_iter()
            .map(|(name, _, value)| (name, value))
            .collect();
        let mut loaded = Frontend::default();
        loaded.load(&saved);
        assert_eq!(loaded.stick_dpad[1], StickDpad::ForceRight);
        assert_eq!(loaded.stick_dpad[0], StickDpad::Off);
        loaded.apply_pads(&mut input);
        for port in 0..PLAYERS {
            assert_eq!(*input.pad_bindings(port), front.pads[port]);
        }
        assert_eq!(input.pad_bindings(0)[Button::L as usize], None);
        assert_eq!(
            input.pad_bindings(PLAYERS - 1)[Button::B as usize],
            Some(Button::A)
        );
    }

    #[test]
    fn binding_changes_apply_both_sides_of_a_swap_and_restore_defaults() {
        let mut input = LiveInput::<()>::new(Default::default());
        let defaults = Frontend::default();
        let mut edited = defaults.clone();
        edited.set(Field::Pad(1, Button::A), "B");
        edited.set(Field::Pad(0, Button::X), "None");
        edited.apply_pads(&mut input);
        assert_eq!(*input.pad_bindings(1), edited.pads[1]);
        assert_eq!(*input.pad_bindings(0), edited.pads[0]);
        defaults.apply_pads(&mut input);
        for port in 0..PLAYERS {
            assert_eq!(*input.pad_bindings(port), defaults.pads[port]);
        }
    }

    #[test]
    fn aspect_edits_apply_to_both_fit_and_cropped_and_old_aspect_loads_as_fit() {
        let mut front = Frontend::default();
        front.set(Field::Scale, "Cropped");
        assert_eq!(front.video.scale, Scale::Cropped);
        front.set(Field::Aspect, "Base");
        assert_eq!(front.video.scale, Scale::CroppedBase);
        front.set(Field::Aspect, "Core");
        assert_eq!(front.video.scale, Scale::Cropped);
        front.load(&[("scale".into(), "Aspect".into())].into());
        assert_eq!(front.video.scale, Scale::Fit);
    }

    #[test]
    fn single_disc_picker_is_only_needed_for_an_empty_tray() {
        let mut snapshot = Snapshot {
            geometry: None,
            disc: None,
            front: Frontend::default(),
            game: false,
            options: vec![],
            categories: vec![],
            descriptors: vec![],
        };
        assert_eq!(snapshot.disc_picker(), None);
        for (count, current, show) in [
            (0, None, false),
            (1, Some(0), false),
            (1, None, true),
            (2, Some(0), true),
        ] {
            snapshot.disc = Some(DiscStatus { count, current });
            assert_eq!(
                snapshot.disc_picker(),
                if show { snapshot.disc } else { None }
            );
        }
    }
}
