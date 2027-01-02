//! ES-DE system metadata for discovery, not emulator or launch policy.
//!
//! Based on `resources/systems/unix/es_systems.xml` and the field meanings in
//! `es-app/src/SystemData.cpp` at ES-DE 0b2897d7d266607cf239138e0a374a4f69a814ed
//! (MIT; see NOTICE). Android has the same systems but different extension
//! lists. Use the Unix lists folded to lowercase, plus CHD for xemu.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The ES-DE system ID is also the folder directly under `%ROMPATH%`.
    pub id: &'static str,
    /// Display name (`fullname` in the XML).
    pub name: &'static str,
    pub theme: &'static str,
    /// Lowercase extensions without leading dots.
    pub extensions: &'static [&'static str],
}

impl Definition {
    /// Match a single extension without a leading dot, ignoring ASCII case.
    pub fn supports(&self, extension: &str) -> bool {
        self.extensions
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(extension))
    }
}

/// Match one complete system folder name, ignoring ASCII case.
pub fn lookup(folder: &str) -> Option<&'static Definition> {
    SYSTEMS
        .iter()
        .find(|system| system.id.eq_ignore_ascii_case(folder))
}

const fn definition(
    id: &'static str,
    name: &'static str,
    theme: &'static str,
    extensions: &'static [&'static str],
) -> Definition {
    Definition {
        id,
        name,
        theme,
        extensions,
    }
}

/// All registered system folders in canonical ID order.
pub static SYSTEMS: &[Definition] = include!("systems/data.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_folder_is_not_a_theme_display_name_or_emulator_hint() {
        let system = lookup("Astrocde").unwrap();
        assert_eq!(system.id, "astrocde");
        assert_eq!(system.name, "Bally Astrocade");
        assert_eq!(system.theme, "astrocade");
        for unknown in [
            "astrocade",
            "Bally Astrocade",
            "gb (gambatte)",
            "roms/gb",
            "",
        ] {
            assert_eq!(lookup(unknown), None);
        }
    }

    #[test]
    fn extensions_are_system_specific_and_match_whole_tokens() {
        let nes = lookup("nes").unwrap();
        for extension in ["NeS", "unif", "7Z"] {
            assert!(nes.supports(extension));
        }
        for extension in ["", ".nes", "game.nes", "ne", "chd", "3dsen"] {
            assert!(!nes.supports(extension));
        }
        assert!(lookup("xbox").unwrap().supports("ChD"));
        assert!(lookup("psx").unwrap().supports("ChD"));
        assert!(lookup("pcfx").unwrap().supports("CUE"));
        assert!(lookup("zx81").unwrap().supports("p"));
    }

    #[test]
    fn pinned_registry_has_unique_ids_and_normalized_extensions() {
        assert_eq!(SYSTEMS.len(), 195);
        assert!(SYSTEMS.windows(2).all(|pair| pair[0].id < pair[1].id));
        for system in SYSTEMS {
            assert_eq!(lookup(system.id), Some(system));
            assert!(!system.extensions.is_empty());
            assert!(system.extensions.windows(2).all(|pair| pair[0] < pair[1]));
            for extension in system.extensions {
                assert!(!extension.is_empty());
                assert!(!extension.contains('.'));
                assert_eq!(*extension, extension.to_ascii_lowercase());
            }
        }
    }
}
