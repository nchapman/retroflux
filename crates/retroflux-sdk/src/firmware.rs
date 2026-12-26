use std::collections::HashSet;

use crate::CoreError;

/// Maximum combined size of a core's required and optional firmware (64 MiB).
pub const MAX_FIRMWARE_BYTES: usize = 64 * 1024 * 1024;

/// A single ASCII filename, not a path. Names start with a letter or digit,
/// allow `.`, `_` and `-` thereafter, never end in `.`, and fit in 255 bytes.
/// Windows device names are reserved on every host, even with extensions.
pub fn valid_firmware_name(name: &str) -> bool {
    if name.len() > 255 {
        return false;
    }
    let stem = name.split('.').next().unwrap().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "NUL" | "AUX")
        || matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        );
    !device
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A file requested separately from content and persistent memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmwareRequirement {
    /// Exact, case-sensitive filename satisfying [`valid_firmware_name`].
    pub name: &'static str,
    /// Exact nonzero length, or the largest accepted one for files listed in
    /// [`Emulator::FIRMWARE_ARCHIVES`](crate::Emulator::FIRMWARE_ARCHIVES).
    /// Size validation does not authenticate the bytes.
    pub size: usize,
    /// Optional files may be absent, but must still validate when supplied.
    pub required: bool,
}

impl FirmwareRequirement {
    /// Check a supplied file's length. Hosts call this before reading the file.
    pub fn check_size(&self, archives: &[&str], length: u64) -> Result<(), CoreError> {
        let size = self.size as u64;
        if !archives.contains(&self.name) {
            if length != size {
                return Err(format!("expected {size} bytes, got {length}").into());
            }
        } else if length == 0 || length > size {
            return Err(format!("expected 1 to {size} bytes, got {length}").into());
        }
        Ok(())
    }

    /// Hosts resolving files must validate the entire list before joining paths.
    pub fn validate_all(requirements: &[Self]) -> Result<(), CoreError> {
        let mut remaining = MAX_FIRMWARE_BYTES;
        let mut names = HashSet::new();
        for file in requirements {
            if !valid_firmware_name(file.name) {
                return Err("invalid firmware filename".into());
            }
            if !names.insert(file.name.to_ascii_lowercase()) {
                return Err(format!("duplicate firmware declaration: {}", file.name).into());
            }
            if file.size == 0 || file.size > remaining {
                return Err(format!(
                    "invalid firmware size for {} (64 MiB total limit)",
                    file.name
                )
                .into());
            }
            remaining -= file.size;
        }
        Ok(())
    }
}

/// Validated, read-only firmware borrowed only during machine construction.
/// Copy any bytes needed by the machine after load.
pub struct Firmware<'a>(&'a [(&'a str, &'a [u8])]);

impl<'a> Firmware<'a> {
    /// Look up an exact filename. Missing optional or undeclared names return `None`.
    pub fn get(&self, name: &str) -> Option<&'a [u8]> {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, bytes)| *bytes)
    }

    pub(crate) fn validate(
        requirements: &[FirmwareRequirement],
        archives: &[&str],
        pins: &[(&str, [u8; 32])],
        files: &'a [(&'a str, &'a [u8])],
    ) -> Result<Self, CoreError> {
        FirmwareRequirement::validate_all(requirements)?;
        for name in archives {
            if !requirements.iter().any(|file| file.name == *name) {
                return Err("undeclared firmware archive".into());
            }
        }
        let mut seen = HashSet::new();
        for &(name, bytes) in files {
            let Some(file) = requirements.iter().find(|file| file.name == name) else {
                return Err("undeclared firmware filename".into());
            };
            if !seen.insert(name) {
                return Err(format!("duplicate firmware: {name}").into());
            }
            file.check_size(archives, bytes.len() as u64)
                .map_err(|error| format!("firmware {name}: {error}"))?;
        }
        for file in requirements {
            if file.required && !seen.contains(file.name) {
                return Err(format!("missing required firmware: {}", file.name).into());
            }
        }
        let firmware = Self(files);
        let mut pinned = HashSet::new();
        for &(name, expected) in pins {
            if !requirements.iter().any(|file| file.name == name) {
                return Err("undeclared firmware BLAKE3 pin".into());
            }
            if !pinned.insert(name) {
                return Err(format!("duplicate firmware BLAKE3 pin: {name}").into());
            }
            if let Some(bytes) = firmware.get(name)
                && *blake3::hash(bytes).as_bytes() != expected
            {
                return Err(format!("firmware {name}: BLAKE3 mismatch").into());
            }
        }
        Ok(firmware)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_unique_exact_declarations_and_allow_optional_absence() {
        let requirements = [FirmwareRequirement {
            name: "boot",
            size: 1,
            required: false,
        }];
        let pin = ("boot", [0; 32]);
        assert!(Firmware::validate(&requirements, &[], &[pin], &[]).is_ok());
        assert!(Firmware::validate(&requirements, &[], &[pin, pin], &[]).is_err());
        assert!(Firmware::validate(&requirements, &[], &[("BOOT", pin.1)], &[]).is_err());
        assert!(Firmware::validate(&requirements, &[], &[pin], &[("boot", &[0])]).is_err());
    }

    #[test]
    fn archives_accept_any_nonempty_length_up_to_their_size() {
        let requirements = [("roms.zip", 3), ("boot", 3)].map(|(name, size)| FirmwareRequirement {
            name,
            size,
            required: false,
        });
        let load = |name, bytes: &[u8]| {
            Firmware::validate(&requirements, &["roms.zip"], &[], &[(name, bytes)]).is_ok()
        };
        assert_eq!(
            [0, 1, 3, 4].map(|n| load("roms.zip", &[0; 4][..n])),
            [false, true, true, false]
        );
        assert_eq!(
            [1, 3, 4].map(|n| load("boot", &[0; 4][..n])),
            [false, true, false]
        );
    }

    #[test]
    fn archives_must_be_declared_and_still_honor_pins() {
        let requirements = [FirmwareRequirement {
            name: "roms.zip",
            size: 3,
            required: false,
        }];
        assert!(Firmware::validate(&requirements, &["other.zip"], &[], &[]).is_err());
        let pin = ("roms.zip", *blake3::hash(&[1]).as_bytes());
        let load = |bytes: &[u8]| {
            Firmware::validate(&requirements, &["roms.zip"], &[pin], &[(pin.0, bytes)]).is_ok()
        };
        assert!(load(&[1]));
        assert!(!load(&[2]));
    }

    #[test]
    fn limit_the_total_size_before_reading_any_files() {
        let file = FirmwareRequirement {
            name: "a",
            size: 64 * 1024 * 1024,
            required: true,
        };
        assert!(FirmwareRequirement::validate_all(&[file]).is_ok());
        let extra = FirmwareRequirement {
            name: "b",
            size: 1,
            required: false,
        };
        assert!(FirmwareRequirement::validate_all(&[file, extra]).is_err());
        assert!(
            FirmwareRequirement::validate_all(&[FirmwareRequirement {
                size: usize::MAX,
                ..file
            }])
            .is_err()
        );
    }

    #[test]
    fn portable_filenames_and_unambiguous_declarations() {
        for name in [
            "",
            ".",
            "..",
            ".a",
            "-a",
            "_a",
            "a.",
            "a/b",
            "a\\b",
            "a:b",
            "a\0",
            "a b",
            "café",
            "CON",
            "prn.bin",
            "Nul.a.b",
            "COM1",
            "lPt9.file",
            "aux",
            &"a".repeat(256),
        ] {
            assert!(!valid_firmware_name(name), "{name:?}");
        }
        for name in ["0", "A-b_c.2", &"a".repeat(255)] {
            assert!(valid_firmware_name(name));
        }
        let file = FirmwareRequirement {
            name: "a.bin",
            required: false,
            size: 1,
        };
        for invalid in [
            file,
            FirmwareRequirement {
                name: "A.BIN",
                ..file
            },
            FirmwareRequirement {
                name: "../a",
                ..file
            },
            FirmwareRequirement {
                name: "b",
                size: 0,
                ..file
            },
        ] {
            assert!(FirmwareRequirement::validate_all(&[file, invalid]).is_err());
        }
    }
}
