use std::collections::HashSet;

use crate::{Control, CoreError, Emulator};

/// A static core preference representable by the legacy libretro option format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreOption {
    pub key: &'static str,
    pub description: &'static str,
    pub default: &'static str,
    pub values: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionCategory {
    pub key: &'static str,
    pub description: &'static str,
    /// Empty when no additional explanation is available.
    pub info: &'static str,
}

/// Optional presentation details for a declared [`CoreOption`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionMetadata {
    pub key: &'static str,
    pub info: &'static str,
    /// A category key, or empty for an uncategorized option.
    pub category: &'static str,
    /// Empty, or one label per value in declaration order.
    pub labels: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputDescriptor {
    pub port: u32,
    pub control: Control,
    pub description: &'static str,
}

pub(crate) fn validate_definitions<E: Emulator>() -> Result<(), CoreError> {
    validate(E::OPTIONS)?;
    let mut seen = HashSet::new();
    for &key in E::STARTUP_ONLY_OPTIONS {
        if !seen.insert(key) || !E::OPTIONS.iter().any(|option| option.key == key) {
            return Err(format!("unknown or duplicate startup-only option {key:?}").into());
        }
    }
    validate_metadata(E::OPTIONS, E::OPTION_CATEGORIES, E::OPTION_METADATA)?;
    validate_inputs(E::INPUT_DESCRIPTORS)
}

pub(crate) fn validate_choice<E: Emulator>(key: &str, value: &str) -> Result<usize, CoreError> {
    let index = E::OPTIONS
        .iter()
        .position(|option| option.key == key)
        .ok_or_else(|| format!("unknown option {key:?}"))?;
    if !E::OPTIONS[index].values.contains(&value) {
        return Err(format!("invalid choice {value:?} for option {key:?}").into());
    }
    Ok(index)
}

pub(crate) fn resolve<'a, E: Emulator>(
    choices: &[(&str, &'a str)],
) -> Result<Vec<(&'static str, &'a str)>, CoreError> {
    let mut resolved: Vec<_> = E::OPTIONS.iter().map(|o| (o.key, o.default)).collect();
    let mut seen = HashSet::new();
    for &(key, value) in choices {
        let index = validate_choice::<E>(key, value)?;
        if !seen.insert(index) {
            return Err(format!("duplicate option {key:?}").into());
        }
        resolved[index].1 = value;
    }
    Ok(resolved)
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
    metadata: &[OptionMetadata],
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
    let mut seen = HashSet::new();
    for entry in metadata {
        let Some(option) = options.iter().find(|option| option.key == entry.key) else {
            return Err(format!("metadata for unknown option {:?}", entry.key).into());
        };
        if !seen.insert(entry.key)
            || entry.info.contains('\0')
            || !entry.category.is_empty() && !keys.contains(entry.category)
            || !entry.labels.is_empty() && entry.labels.len() != option.values.len()
            || entry.labels.iter().any(|label| label.contains('\0'))
        {
            return Err(format!("invalid or duplicate metadata for option {:?}", entry.key).into());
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
        if option.values.len() > 128 {
            return Err(format!("option {key:?} exceeds 128 choices").into());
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
    fn invalid_or_ambiguous_legacy_definitions_are_rejected() {
        let valid = CoreOption {
            key: "speed",
            description: "Speed",
            values: &["1", "2"],
            default: "2",
        };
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
        let options = [CoreOption {
            key: "filter",
            description: "Filter",
            values: &["0", "1"],
            default: "0",
        }];
        let category = OptionCategory {
            key: "video",
            description: "Video",
            info: "",
        };
        let entry = OptionMetadata {
            key: "filter",
            info: "Select a filter",
            category: "video",
            labels: &["Off", "On"],
        };
        validate_metadata(&options, &[category], &[entry]).unwrap();
        validate_metadata(
            &options,
            &[],
            &[OptionMetadata {
                category: "",
                info: "",
                labels: &[],
                ..entry
            }],
        )
        .unwrap();
        assert!(validate_metadata(&options, &[category, category], &[]).is_err());
        assert!(validate_metadata(&options, &[category], &[entry, entry]).is_err());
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
            assert!(validate_metadata(&options, &[invalid], &[]).is_err());
        }
        for invalid in [
            OptionMetadata {
                key: "other",
                ..entry
            },
            OptionMetadata {
                category: "missing",
                ..entry
            },
            OptionMetadata {
                info: "bad\0info",
                ..entry
            },
            OptionMetadata {
                labels: &["Only"],
                ..entry
            },
            OptionMetadata {
                labels: &["Off", "O\0n"],
                ..entry
            },
        ] {
            assert!(validate_metadata(&options, &[category], &[invalid]).is_err());
        }
    }

    #[test]
    fn choices_must_fit_the_abi_array() {
        let option = CoreOption {
            key: "speed",
            description: "Speed",
            values: &["1"; 129],
            default: "1",
        };
        assert!(validate(&[option]).unwrap_err().to_string().contains("128"));
    }

    #[test]
    fn inputs_are_unique_by_port_and_control_and_have_c_string_descriptions() {
        let input = InputDescriptor {
            port: 0,
            control: Control {
                device: crate::Device::Joypad,
                index: 0,
                id: 1,
            },
            description: "Jump",
        };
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
