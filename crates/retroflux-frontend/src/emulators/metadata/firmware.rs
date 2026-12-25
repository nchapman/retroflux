//! RetroArch 69a4f0e, core_info.c:1611–1668, 2261–2290: numbered paths
//! relative to the system directory. Unlike RetroArch we require an explicit
//! false `opt` rather than inferring a requirement from an absent flag.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

// The upstream key prefix has room for two index digits and an underscore.
const MAX_FILES: usize = 100;

pub(super) fn check(text: &str, system: &Path) -> Result<(), String> {
    let Some(required) = requirements(text) else {
        return Ok(());
    };
    for name in required {
        let mut path = system.to_owned();
        // Never look up a child through a redirected directory.
        for part in name.split('/') {
            if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                return Err(missing(system, name));
            }
            path.push(part);
        }
        if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(missing(system, name));
        }
    }
    Ok(())
}

fn missing(system: &Path, name: &str) -> String {
    format!(
        "Missing required firmware: {}. Install it as a regular file without symlinks.",
        system.join(name).display()
    )
}

fn requirements(text: &str) -> Option<Vec<&str>> {
    let mut fields = BTreeMap::new();
    for (key, value) in super::fields(text)? {
        if key.to_ascii_lowercase().starts_with("firmware")
            && (key.bytes().any(|b| b.is_ascii_uppercase()) || fields.insert(key, value).is_some())
        {
            return None;
        }
    }
    let raw = fields.remove("firmware_count")?;
    let count = raw.parse::<usize>().ok()?;
    if count > MAX_FILES || count.to_string() != raw {
        return None;
    }

    // Validate the whole table before acting on any one entry.
    let mut names = BTreeSet::new();
    let mut required = Vec::new();
    for index in 0..count {
        let name = fields.remove(format!("firmware{index}_path").as_str())?;
        if !valid_path(name) || !names.insert(name.to_ascii_lowercase()) {
            return None;
        }
        fields.remove(format!("firmware{index}_desc").as_str());
        match fields.remove(format!("firmware{index}_opt").as_str())? {
            "false" | "0" => required.push(name),
            "true" | "1" => (),
            _ => return None,
        }
    }
    fields.is_empty().then_some(required)
}

fn valid_path(name: &str) -> bool {
    name.len() <= 1024
        && name.split('/').all(|part| {
            part.len() <= 255
                && !part.is_empty()
                && !part.starts_with(['.', ' '])
                && !part.ends_with(['.', ' '])
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._- ()".contains(&b))
        })
}

#[cfg(test)]
mod tests {
    use super::super::{DLL_SUFFIX, MAX_BYTES, check_firmware};
    use std::fs;

    const REQUIRED: &str =
        "firmware_count = 1\nfirmware0_path = dc/boot.bin\nfirmware0_opt = false\n";

    #[test]
    fn checks_only_required_regular_files_under_system() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join(format!("test_libretro{DLL_SUFFIX}"));
        let bios = dir.path().join("BIOS");
        let boot = bios.join("dc/boot.bin");
        assert!(check_firmware(&library, &bios).is_ok());
        fs::write(
            library.with_extension("info"),
            r#"
            firmware_count = "2"
            firmware0_path = optional.bin
            firmware0_opt = "true"
            firmware1_desc = "Boot ROM"
            firmware1_opt = "false" # required
            firmware1_path = "dc/boot.bin"
        "#,
        )
        .unwrap();
        let message = check_firmware(&library, &bios).unwrap_err();
        assert!(message.contains("Missing required firmware"));
        assert!(message.contains(boot.to_str().unwrap()));
        assert!(!bios.exists());
        fs::create_dir_all(&boot).unwrap();
        assert!(check_firmware(&library, &bios).is_err());
        fs::remove_dir(&boot).unwrap();
        fs::write(&boot, b"fixture").unwrap();
        assert!(check_firmware(&library, &bios).is_ok());
    }

    #[test]
    fn uncertain_tables_do_not_block_launch() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join(format!("test_libretro{DLL_SUFFIX}"));
        let bios = dir.path().join("BIOS");
        for text in [
            REQUIRED.replace("false", "1"),
            REQUIRED.replace("false", "maybe"),
            REQUIRED.replace("firmware0_opt = false", ""),
            REQUIRED.replace("firmware_count = 1", ""),
            REQUIRED.replace("1", "2"),
            REQUIRED.replace("1", "4294967295"),
            format!("{REQUIRED}firmware_count = 1"),
            format!("{REQUIRED}firmware0_opt = true"),
            format!("{REQUIRED}firmware1_path = unexpected.bin"),
            format!("{REQUIRED}#include other.info"),
            format!("{REQUIRED}invalid"),
            format!("{REQUIRED}#{}", " ".repeat(MAX_BYTES as usize)),
        ] {
            fs::write(library.with_extension("info"), &text).unwrap();
            assert!(check_firmware(&library, &bios).is_ok(), "{text:?}");
        }
    }

    #[test]
    fn rejects_ambiguous_and_non_relative_names_before_probing() {
        for name in [
            "",
            "../boot",
            "dc/../boot",
            "dc//boot",
            "./boot",
            "/boot",
            "C:/boot",
            r"dc\boot",
            "boot:stream",
            "*.bin",
            "a|b",
        ] {
            assert!(
                super::requirements(&REQUIRED.replace("dc/boot.bin", name)).is_none(),
                "{name}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_sidecar_directory_or_file_links() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join(format!("test_libretro{DLL_SUFFIX}"));
        let bios = dir.path().join("BIOS");
        let info = library.with_extension("info");
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("boot.bin"), b"fixture").unwrap();
        fs::write(outside.join("test.info"), REQUIRED).unwrap();
        symlink(outside.join("test.info"), &info).unwrap();
        assert!(check_firmware(&library, &bios).is_ok());
        fs::remove_file(&info).unwrap();
        fs::write(info, REQUIRED).unwrap();
        fs::create_dir(&bios).unwrap();
        symlink(&outside, bios.join("dc")).unwrap();
        assert!(check_firmware(&library, &bios).is_err());
        fs::remove_file(bios.join("dc")).unwrap();
        fs::create_dir(bios.join("dc")).unwrap();
        symlink(outside.join("boot.bin"), bios.join("dc/boot.bin")).unwrap();
        assert!(check_firmware(&library, &bios).is_err());
    }
}
