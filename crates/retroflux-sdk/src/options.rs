use std::collections::HashSet;

use crate::CoreError;

/// A static core preference representable by the legacy libretro option format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreOption {
    pub key: &'static str,
    pub description: &'static str,
    pub default: &'static str,
    pub values: &'static [&'static str],
}

pub(crate) fn validate(options: &[CoreOption]) -> Result<(), CoreError> {
    let mut keys = HashSet::new();
    for option in options {
        let key = option.key;
        if key.is_empty() || key.contains('\0') || !keys.insert(key) {
            return Err(format!("invalid or duplicate option key {key:?}").into());
        }
        if option.description.is_empty() || option.description.contains(['\0', ';']) {
            return Err(format!("invalid description for option {key:?}").into());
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
}
