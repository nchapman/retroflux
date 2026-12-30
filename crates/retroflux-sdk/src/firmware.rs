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
    /// Exact nonzero length, or the inclusive upper bound for an archive.
    pub size: usize,
    /// Optional files may be absent, but must still validate when supplied.
    pub required: bool,
    /// Accept a variable, nonzero length up to `size`.
    pub archive: bool,
    /// The libretro export checks beside the game before the system directory.
    pub beside_content: bool,
    /// Optional BLAKE3 digest, checked whenever this file is supplied.
    pub blake3: Option<[u8; 32]>,
}

impl FirmwareRequirement {
    pub const fn required(name: &'static str, size: usize) -> Self {
        Self {
            name,
            size,
            required: true,
            archive: false,
            beside_content: false,
            blake3: None,
        }
    }

    pub const fn optional(name: &'static str, size: usize) -> Self {
        Self {
            required: false,
            ..Self::required(name, size)
        }
    }

    #[must_use]
    pub const fn blake3(mut self, digest: [u8; 32]) -> Self {
        self.blake3 = Some(digest);
        self
    }

    /// Accept 1 through `size` bytes. The core must validate the archive contents;
    /// the SDK neither extracts them nor relaxes a BLAKE3 pin.
    #[must_use]
    pub const fn archive(mut self) -> Self {
        self.archive = true;
        self
    }

    /// In libretro, try the directory of an absolute game path first. Only absence
    /// permits fallback to the system directory. Native hosts supply bytes explicitly.
    #[must_use]
    pub const fn beside_content(mut self) -> Self {
        self.beside_content = true;
        self
    }

    /// Check a supplied file's length before allocating or reading its bytes.
    pub fn check_size(&self, length: u64) -> Result<(), CoreError> {
        let size = self.size as u64;
        if self.archive {
            if !(1..=size).contains(&length) {
                return Err(format!("expected 1 to {size} bytes, got {length}").into());
            }
        } else if length != size {
            return Err(format!("expected {size} bytes, got {length}").into());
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
pub(crate) struct Firmware<'a>(&'a [(&'a str, &'a [u8])]);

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
        files: &'a [(&'a str, &'a [u8])],
    ) -> Result<Self, CoreError> {
        // Static names and sizes have already passed validate_declarations.
        let mut seen = HashSet::new();
        for &(name, bytes) in files {
            let Some(file) = requirements.iter().find(|file| file.name == name) else {
                return Err("undeclared firmware filename".into());
            };
            if !seen.insert(name) {
                return Err(format!("duplicate firmware: {name}").into());
            }
            file.check_size(bytes.len() as u64)
                .map_err(|error| format!("firmware {name}: {error}"))?;
            if let Some(expected) = file.blake3
                && *blake3::hash(bytes).as_bytes() != expected
            {
                return Err(format!("firmware {name}: BLAKE3 mismatch").into());
            }
        }
        for file in requirements {
            if file.required && !seen.contains(file.name) {
                return Err(format!("missing required firmware: {}", file.name).into());
            }
        }
        Ok(Self(files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_checked_only_when_optional_firmware_is_present() {
        let requirements =
            [FirmwareRequirement::optional("boot", 1).blake3(*blake3::hash(&[1]).as_bytes())];
        assert!(
            Firmware::validate(&requirements, &[])
                .unwrap()
                .get("boot")
                .is_none()
        );
        assert!(Firmware::validate(&requirements, &[("BOOT", &[1])]).is_err());
        assert!(Firmware::validate(&requirements, &[("boot", &[0])]).is_err());
        let firmware = Firmware::validate(&requirements, &[("boot", &[1])]).unwrap();
        assert_eq!(firmware.get("boot"), Some(&[1][..]));
        assert_eq!(firmware.get("BOOT"), None);
    }

    #[test]
    fn limit_the_total_size_before_reading_any_files() {
        let file = FirmwareRequirement::required("a", 64 * 1024 * 1024);
        assert!(FirmwareRequirement::validate_all(&[file]).is_ok());
        let extra = FirmwareRequirement::optional("b", 1);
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
        let file = FirmwareRequirement::optional("a.bin", 1);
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
