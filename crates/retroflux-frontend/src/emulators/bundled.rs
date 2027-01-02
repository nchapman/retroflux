//! Fixed release IDs, not executable paths supplied by game metadata.
//! RetroArch 69a4f0e core_info.c uses supported_extensions from core info
//! files. Here the system also matters (e.g. Sega and PSX both use .bin).

/// The library applies its own per-system rules to this capability filter.
#[cfg(feature = "playback")]
pub(crate) fn bundled_extensions() -> Vec<&'static str> {
    let mut formats: Vec<_> = CORES
        .iter()
        .flat_map(|(_, _, formats)| formats.iter().copied())
        .collect();
    formats.sort_unstable();
    formats.dedup();
    formats
}

/// Choose the system folder for a standalone diagnostic fixture. Never
/// guess between unrelated systems sharing an extension (ZIP, BIN).
pub fn fixture_system(folder: &str, extension: &str) -> Option<&'static str> {
    let mut matches = CORES
        .iter()
        .filter(|(_, _, formats)| formats.contains(&extension));
    let (_, systems, _) = matches.next()?;
    if matches.next().is_some() {
        let id = retroflux_library::systems::lookup(folder)?.id;
        return bundled_core(id, extension).map(|_| id);
    }
    systems
        .iter()
        .copied()
        .find(|id| *id == extension)
        .or_else(|| systems.first().copied())
}

const CORES: &[(&str, &[&str], &[&str])] = &[
    ("retroflux_pulse", &["pulse"], &["pulse", "zip", "7z"]),
    // P8 loads PNG cartridges, not plain .p8 source.
    ("retroflux_p8", &["pico8"], &["png"]),
    ("retroflux_gb", &["gb", "gbc"], &["gb", "gbc", "zip", "7z"]),
    ("retroflux_gba", &["gba"], &["gba", "zip", "7z"]),
    ("retroflux_nes", &["nes", "famicom"], &["nes", "zip", "7z"]),
    (
        "retroflux_snes",
        &["snes", "sfc", "snesna"],
        &["sfc", "smc", "swc", "fig", "bs", "st", "zip", "7z"],
    ),
    (
        "retroflux_md",
        &["genesis", "megadrive", "megadrivejp"],
        &["md", "gen", "bin", "zip", "7z"],
    ),
    (
        "retroflux_md",
        &["mastersystem", "mark3"],
        &["sms", "zip", "7z"],
    ),
    ("retroflux_md", &["gamegear"], &["gg", "zip", "7z"]),
    // DC v0.1.0 (664e681e), src/frontend.rs:258.
    ("retroflux_dc", &["dreamcast"], &["chd"]),
    (
        "retroflux_psx",
        &["psx"],
        &[
            "chd",
            "bin",
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "m3u",
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "cue",
        ],
    ),
];

/// Whether Retroflux has its own emulator for a system's folder name.
pub(crate) fn plays(folder: &str) -> bool {
    CORES
        .iter()
        .flat_map(|(_, systems, _)| systems.iter())
        .any(|system| system.eq_ignore_ascii_case(folder))
}

// The package tools require a complete set of reviewed pins for both apps.
// A catalog listing, including a new default awaiting pins, is not authorization.
const BUNDLE_LOCK: &str = include_str!("../../../../tools/bundled-cores.lock");
static PINNED: std::sync::LazyLock<std::collections::BTreeSet<(&str, &str)>> =
    std::sync::LazyLock::new(|| {
        BUNDLE_LOCK
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut fields = line.split_ascii_whitespace();
                Some((fields.next()?, fields.next()?))
            })
            .collect()
    });

/// Only known IDs can run from the application directory.
pub fn is_bundled_id(target: &str, id: &str) -> bool {
    let canonical = match id {
        "retroflux_pico" => "retroflux_p8",
        "retroflux_genesis" => "retroflux_md",
        _ => id,
    };
    canonical == "retroflux_pulse" || PINNED.contains(&(target, canonical))
}

/// Return the core ID (without `_libretro` or a platform suffix).
/// The host must still choose a trusted directory and verify availability.
pub fn bundled_core(system: &str, extension: &str) -> Option<&'static str> {
    CORES.iter().find_map(|&(id, systems, formats)| {
        (systems.contains(&system)
            && formats
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(extension)))
        .then_some(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulator_mappings_use_library_system_ids() {
        for &(id, systems, _) in CORES {
            if id != "retroflux_pulse" {
                for system in systems {
                    assert_eq!(
                        retroflux_library::systems::lookup(system).map(|def| def.id),
                        Some(*system)
                    );
                }
            }
        }
    }

    #[test]
    fn bundled_lock_has_the_expected_format() {
        let mut lines = BUNDLE_LOCK.lines();
        let snapshot = lines
            .next()
            .unwrap()
            .strip_prefix("# retroflux-db ")
            .unwrap();
        assert_eq!(snapshot.len(), 64);
        assert!(snapshot.bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(!PINNED.is_empty());
        for line in lines {
            assert_eq!(line.split_ascii_whitespace().count(), 8, "{line}");
        }
    }

    #[test]
    fn pinned_cores_have_frontend_mappings() {
        for &(_, id) in PINNED.iter() {
            if id.starts_with("retroflux_") {
                assert!(CORES.iter().any(|&(known, _, _)| known == id), "{id}");
                continue;
            }
            assert!(
                crate::emulators::system_folders()
                    .any(|def| crate::emulators::es_de::emulators(def.id).contains(&id)),
                "{id}"
            );
        }
    }

    #[test]
    fn standalone_fixtures_do_not_guess_ambiguous_formats() {
        assert_eq!(fixture_system("games", "zip"), None);
        assert_eq!(fixture_system("games", "chd"), None);
        assert_eq!(fixture_system("dreamcast", "chd"), Some("dreamcast"));
        assert_eq!(fixture_system("psx", "chd"), Some("psx"));
        assert_eq!(fixture_system("PSX", "bin"), Some("psx"));
        assert_eq!(fixture_system("games", "gbc"), Some("gbc"));
        assert_eq!(fixture_system("games", "smc"), Some("snes"));
    }

    #[test]
    fn p8_uses_png_cartridges_only_in_the_pico8_system() {
        assert_eq!(bundled_core("pico8", "PNG"), Some("retroflux_p8"));
        assert_eq!(bundled_core("pico8", "p8"), None);
        assert_eq!(bundled_core("nes", "png"), None);
    }

    #[test]
    fn overlapping_formats_require_the_right_system() {
        assert_eq!(bundled_core("psx", "BIN"), Some("retroflux_psx"));
        assert_eq!(
            bundled_core("psx", "M3U").is_some(),
            cfg!(any(target_os = "macos", target_os = "linux"))
        );
        assert_eq!(bundled_core("megadrive", "bin"), Some("retroflux_md"));
        assert_eq!(bundled_core("psx", "zip"), None);
        assert_eq!(bundled_core("psx", "7z"), None);
        assert_eq!(bundled_core("gb", "7Z"), Some("retroflux_gb"));
        assert_eq!(bundled_core("segacd", "chd"), None);
        assert_eq!(bundled_core("../gb", "gb"), None);
        assert_eq!(bundled_core("nes", "fds"), None);
    }
}
