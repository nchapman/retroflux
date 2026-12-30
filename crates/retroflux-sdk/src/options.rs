use std::collections::HashSet;

use crate::{AnalogAxis, AnalogStick, Button, Control, CoreError, Emulator};

/// One selection in a live notification. `previous` is the last accepted
/// frontend selection, not a value inferred from restored machine state.
/// Equal values still matter to cores that treat updates as commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionUpdate {
    pub(crate) index: usize,
    pub key: &'static str,
    pub previous: &'static str,
    pub value: &'static str,
}

impl OptionUpdate {
    pub fn changed(&self) -> bool {
        self.previous != self.value
    }
}

/// A static core preference representable by the legacy libretro option format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreOption {
    pub key: &'static str,
    pub description: &'static str,
    pub default: &'static str,
    pub values: &'static [&'static str],
    /// Live changes require a reload; mention this in the description.
    pub startup_only: bool,
    /// Empty when no additional explanation is available.
    pub info: &'static str,
    /// A category key, or empty for an uncategorized option.
    pub category: &'static str,
    /// Empty, or one label per value in declaration order. Empty labels use the value.
    pub labels: &'static [&'static str],
}

impl CoreOption {
    /// Declare 1–127 distinct values, including the default.
    pub const fn new(
        key: &'static str,
        description: &'static str,
        default: &'static str,
        values: &'static [&'static str],
    ) -> Self {
        Self {
            key,
            description,
            default,
            values,
            startup_only: false,
            info: "",
            category: "",
            labels: &[],
        }
    }

    #[must_use]
    pub const fn startup_only(mut self) -> Self {
        self.startup_only = true;
        self
    }

    #[must_use]
    pub const fn labels(mut self, labels: &'static [&'static str]) -> Self {
        self.labels = labels;
        self
    }

    #[must_use]
    pub const fn category(mut self, category: &'static str) -> Self {
        self.category = category;
        self
    }

    #[must_use]
    pub const fn info(mut self, info: &'static str) -> Self {
        self.info = info;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionCategory {
    pub key: &'static str,
    pub description: &'static str,
    /// Empty when no additional explanation is available.
    pub info: &'static str,
}

/// One physical port in [`Emulator::JOYPAD_PORTS`], in port-number order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoypadPort {
    /// A named default pad, plus any loaded joypad subclasses.
    Pad(&'static str),
    /// Advertise no device for this port, without renumbering later ports.
    Disconnected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputDescriptor {
    pub port: u32,
    pub control: Control,
    pub description: &'static str,
}

impl InputDescriptor {
    pub const fn button(port: u32, button: Button, description: &'static str) -> Self {
        Self {
            port,
            control: button.control(),
            description,
        }
    }

    pub const fn analog(
        port: u32,
        stick: AnalogStick,
        axis: AnalogAxis,
        description: &'static str,
    ) -> Self {
        Self {
            port,
            control: Control::analog(stick, axis),
            description,
        }
    }

    pub const fn analog_button(port: u32, button: Button, description: &'static str) -> Self {
        Self {
            port,
            control: Control::analog_button(button),
            description,
        }
    }
}

pub(crate) fn validate_definitions<E: Emulator>() -> Result<(), CoreError> {
    validate(E::OPTIONS)?;
    validate_metadata(E::OPTIONS, E::OPTION_CATEGORIES)?;
    validate_inputs(E::INPUT_DESCRIPTORS)?;
    validate_ports(E::JOYPAD_PORTS, E::INPUT_DESCRIPTORS)
}

pub(crate) fn validate_choice<E: Emulator>(
    key: &str,
    value: &str,
) -> Result<(usize, &'static str), CoreError> {
    let index = E::OPTIONS
        .iter()
        .position(|option| option.key == key)
        .ok_or_else(|| format!("unknown option {key:?}"))?;
    let selected = E::OPTIONS[index]
        .values
        .iter()
        .copied()
        .find(|&v| v == value)
        .ok_or_else(|| format!("invalid choice {value:?} for option {key:?}"))?;
    Ok((index, selected))
}

pub(crate) fn resolve<E: Emulator>(
    choices: &[(&str, &str)],
) -> Result<Vec<(&'static str, &'static str)>, CoreError> {
    let mut resolved: Vec<_> = E::OPTIONS.iter().map(|o| (o.key, o.default)).collect();
    let mut seen = HashSet::new();
    for &(key, value) in choices {
        let (index, value) = validate_choice::<E>(key, value)?;
        if !seen.insert(index) {
            return Err(format!("duplicate option {key:?}").into());
        }
        resolved[index].1 = value;
    }
    Ok(resolved)
}

fn validate_ports(ports: &[JoypadPort], inputs: &[InputDescriptor]) -> Result<(), CoreError> {
    if ports.is_empty() {
        return Ok(());
    }
    let mut buttons = HashSet::new();
    for input in inputs {
        let port = input.port as usize;
        if !matches!(ports.get(port), Some(JoypadPort::Pad(_)))
            || !matches!(
                input.control.device,
                crate::Device::Joypad | crate::Device::Analog
            )
        {
            return Err(format!("input does not match joypad port {port}").into());
        }
        if input.control.device == crate::Device::Joypad {
            buttons.insert(port);
        }
    }
    for (index, port) in ports.iter().enumerate() {
        if let JoypadPort::Pad(name) = port
            && (!crate::valid_label(name) || !buttons.contains(&index))
        {
            return Err(
                format!("joypad port {index} requires a name and button descriptor").into(),
            );
        }
    }
    Ok(())
}

fn validate_inputs(inputs: &[InputDescriptor]) -> Result<(), CoreError> {
    let mut controls = HashSet::new();
    for input in inputs {
        if input.description.is_empty()
            || input.description.contains('\0')
            || !controls.insert((input.port, input.control))
        {
            return Err(format!("invalid or duplicate input descriptor {input:?}").into());
        }
    }
    Ok(())
}

fn validate_metadata(
    options: &[CoreOption],
    categories: &[OptionCategory],
) -> Result<(), CoreError> {
    let mut keys = HashSet::new();
    for category in categories {
        if category.key.is_empty()
            || category.key.contains('\0')
            || !keys.insert(category.key)
            || category.description.is_empty()
            || category.description.contains('\0')
            || category.info.contains('\0')
        {
            return Err(format!("invalid or duplicate option category {:?}", category.key).into());
        }
    }
    for entry in options {
        if entry.info.contains('\0')
            || !entry.category.is_empty() && !keys.contains(entry.category)
            || !entry.labels.is_empty() && entry.labels.len() != entry.values.len()
            || entry.labels.iter().any(|label| label.contains('\0'))
        {
            return Err(format!("invalid metadata for option {:?}", entry.key).into());
        }
    }
    Ok(())
}

fn validate(options: &[CoreOption]) -> Result<(), CoreError> {
    let mut keys = HashSet::new();
    for option in options {
        let key = option.key;
        if key.is_empty() || key.contains('\0') || !keys.insert(key) {
            return Err(format!("invalid or duplicate option key {key:?}").into());
        }
        if option.description.is_empty() || option.description.contains(['\0', ';']) {
            return Err(format!("invalid description for option {key:?}").into());
        }
        // libretro.h permits a full array, but RetroArch 69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576
        // core_option_manager.c scans for a terminator in both v1 conversion and v2 setup.
        if option.values.len() > 127 {
            return Err(format!("option {key:?} exceeds 127 choices").into());
        }
        let mut values = HashSet::new();
        for &value in option.values {
            if value.is_empty() || value.contains(['\0', '|']) || !values.insert(value) {
                return Err(
                    format!("invalid or duplicate choice {value:?} for option {key:?}").into(),
                );
            }
        }
        if !values.contains(option.default) {
            return Err(format!("undeclared default for option {key:?}").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_ports_match_pad_descriptors() {
        use JoypadPort::{Disconnected, Pad};
        let inputs = [
            InputDescriptor::button(1, Button::A, "Jump"),
            InputDescriptor::analog(1, AnalogStick::Left, AnalogAxis::X, "Steer"),
        ];
        let ports = [Disconnected, Pad("Driver")];
        validate_ports(&ports, &inputs).unwrap();
        assert!(validate_ports(&ports, &inputs[1..]).is_err());
        assert!(validate_ports(&ports[..1], &inputs).is_err());
        assert!(validate_ports(&[Disconnected, Disconnected], &inputs).is_err());
        assert!(validate_ports(&[Disconnected, Pad("bad\0name")], &inputs).is_err());
    }

    #[test]
    fn invalid_or_ambiguous_legacy_definitions_are_rejected() {
        let valid = CoreOption::new("speed", "Speed", "2", &["1", "2"]);
        validate(&[valid]).unwrap();
        assert!(validate(&[valid, valid]).is_err());
        for key in ["", "a\0b"] {
            assert!(validate(&[CoreOption { key, ..valid }]).is_err());
        }
        for description in ["", "a;b", "a\0b"] {
            assert!(
                validate(&[CoreOption {
                    description,
                    ..valid
                }])
                .is_err()
            );
        }
        for values in [
            &[][..],
            &["2", ""],
            &["2", "2"],
            &["2", "a|b"],
            &["2", "a\0b"],
            &["1"],
        ] {
            assert!(validate(&[CoreOption { values, ..valid }]).is_err());
        }
    }

    #[test]
    fn metadata_references_unique_options_categories_and_aligned_labels() {
        let option = CoreOption::new("filter", "Filter", "0", &["0", "1"]);
        let category = OptionCategory {
            key: "video",
            description: "Video",
            info: "",
        };
        let entry = option
            .category("video")
            .info("Select a filter")
            .labels(&["Off", "On"]);
        validate_metadata(&[entry], &[category]).unwrap();
        validate_metadata(&[option], &[]).unwrap();
        assert!(validate_metadata(&[entry], &[category, category]).is_err());
        for invalid in [
            OptionCategory {
                key: "",
                ..category
            },
            OptionCategory {
                description: "",
                ..category
            },
            OptionCategory {
                info: "bad\0info",
                ..category
            },
        ] {
            assert!(validate_metadata(&[entry], &[invalid]).is_err());
        }
        for invalid in [
            entry.category("missing"),
            entry.info("bad\0info"),
            entry.labels(&["Only"]),
            entry.labels(&["Off", "O\0n"]),
        ] {
            assert!(validate_metadata(&[invalid], &[category]).is_err());
        }
    }

    #[test]
    fn typed_controls_match_device_indices() {
        use crate::Device;
        for (control, device, index, id) in [
            (
                InputDescriptor::button(0, Button::A, "Jump").control,
                Device::Joypad,
                0,
                8,
            ),
            (
                InputDescriptor::analog(0, AnalogStick::Left, AnalogAxis::Y, "Aim").control,
                Device::Analog,
                0,
                1,
            ),
            (
                Control::analog(AnalogStick::Right, AnalogAxis::X),
                Device::Analog,
                1,
                0,
            ),
            (
                InputDescriptor::analog_button(0, Button::R2, "Gas").control,
                Device::Analog,
                2,
                13,
            ),
        ] {
            assert_eq!(control, Control { device, index, id });
        }
    }

    #[test]
    fn inputs_are_unique_by_port_and_control_and_have_c_string_descriptions() {
        let input = InputDescriptor::button(0, Button::Y, "Jump");
        validate_inputs(&[input, InputDescriptor { port: 1, ..input }]).unwrap();
        assert!(
            validate_inputs(&[
                input,
                InputDescriptor {
                    description: "Fire",
                    ..input
                }
            ])
            .is_err()
        );
        for description in ["", "bad\0input"] {
            assert!(
                validate_inputs(&[InputDescriptor {
                    description,
                    ..input
                }])
                .is_err()
            );
        }
    }
}
