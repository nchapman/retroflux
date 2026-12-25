//! Optional hints only. RetroArch 69a4f0e, core_info.c:1736–1744, 2119–2124
//! reads `supported_extensions` as a pipe list from the core's `.info` file.
use std::env::consts::DLL_SUFFIX;
use std::fs::File;
use std::io::Read;
use std::path::Path;

mod firmware;

const MAX_BYTES: u64 = 64 * 1024;

/// Only an unambiguous list can rule out a candidate. Never open the library.
pub(super) fn supports(library: &Path, extension: &str) -> Option<bool> {
    if !valid_extension(extension) {
        return None;
    }
    parse(&read_info(library)?, extension)
}

/// Missing or uncertain metadata leaves the decision to the selected core.
pub(super) fn check_firmware(library: &Path, system: &Path) -> Result<(), String> {
    let Some(text) = read_info(library) else {
        return Ok(());
    };
    firmware::check(&text, system)
}

fn read_info(library: &Path) -> Option<String> {
    let id = library
        .file_name()?
        .to_str()?
        .strip_suffix(DLL_SUFFIX)?
        .strip_suffix("_libretro")?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }

    let path = library.with_extension("info");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    let bytes = File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if bytes as u64 != meta.len() {
        return None;
    }
    Some(text)
}

fn valid_extension(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn parse(text: &str, extension: &str) -> Option<bool> {
    let mut result = None;
    for (key, value) in fields(text)? {
        if key.eq_ignore_ascii_case("supported_extensions") {
            if result.is_some() || !value.split('|').all(valid_extension) {
                return None;
            }
            result = Some(
                value
                    .split('|')
                    .any(|ext| ext.eq_ignore_ascii_case(extension)),
            );
        }
    }
    result
}

fn fields(text: &str) -> Option<Vec<(&str, &str)>> {
    let mut fields = Vec::new();
    for line in text.lines() {
        if line.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return None;
        }
        let line = line.trim_ascii();
        // Do not interpret config directives or follow references to other files.
        if line.starts_with("#include") || line.starts_with("#reference") {
            return None;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let key = key.trim_ascii_end();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        let value = field(value.trim_ascii_start())?;
        fields.push((key, value));
    }
    Some(fields)
}

fn field(value: &str) -> Option<&str> {
    if let Some(quoted) = value.strip_prefix('"') {
        let (value, rest) = quoted.split_once('"')?;
        let rest = rest.trim_ascii_start();
        return (rest.is_empty() || rest.starts_with('#')).then_some(value);
    }
    let token = value.split('#').next()?.trim_ascii_end();
    (!token.is_empty() && !token.contains(['"', ' ', '\t'])).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exact_case_insensitive_tokens_only() {
        let text = "# core\r\ndisplay_name = \"Game #1\"\r\n Supported_Extensions = \"GBc|7z|GBA\" # formats\r\n";
        assert_eq!(parse(text, "gbC"), Some(true));
        assert_eq!(parse(text, "7Z"), Some(true));
        assert_eq!(parse(text, "gb"), Some(false));
        assert_eq!(parse("supported_extensions = gb|gba", "GBA"), Some(true));
    }

    #[test]
    fn uncertain_lists_never_rule_a_core_in_or_out() {
        for text in [
            "# supported_extensions = gb",
            "other_supported_extensions = gb",
            "supported_extensions = gb\nSUPPORTED_EXTENSIONS = gba",
            "supported_extensions = gb\nsupported_extensions = gb",
            "supported_extensions = gb\n#include \"other.info\"",
            "supported_extensions = gb\ninvalid",
            "supported_extensions = \"gb\" trailing",
            "supported_extensions = \"gb",
            "supported_extensions = \"\"",
            "supported_extensions = gb|",
            "supported_extensions = gb||gba",
            "supported_extensions = gb,gbc",
            "supported_extensions = gb|.gba",
            "supported_extensions = gb|*",
            "supported_extensions = gb\0",
        ] {
            assert_eq!(parse(text, "gb"), None, "{text:?}");
            assert_eq!(parse(text, "nes"), None, "{text:?}");
        }
    }

    #[test]
    fn reads_only_a_bounded_regular_sibling_without_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join(format!("my-core_libretro{DLL_SUFFIX}"));
        let info = dir.path().join("my-core_libretro.info");
        assert_eq!(supports(&library, "gb"), None);
        fs::create_dir(&info).unwrap();
        assert_eq!(supports(&library, "gb"), None);
        fs::remove_dir(&info).unwrap();
        fs::write(&info, b"supported_extensions = gb\n#\xff").unwrap();
        assert_eq!(supports(&library, "gb"), None);
        fs::write(&info, "supported_extensions = gb").unwrap();
        assert_eq!(supports(&library, "gb"), Some(true));
        assert_eq!(supports(&library, "nes"), Some(false));
        assert_eq!(supports(&library, ""), None);
        assert_eq!(supports(&library.with_extension("other"), "gb"), None);
        let mut padded = String::from("supported_extensions = gb\n#");
        padded.push_str(&" ".repeat(MAX_BYTES as usize - padded.len()));
        fs::write(&info, &padded).unwrap();
        assert_eq!(supports(&library, "gb"), Some(true));
        padded.push(' ');
        fs::write(&info, padded).unwrap();
        assert_eq!(supports(&library, "gb"), None);

        #[cfg(unix)]
        {
            fs::remove_file(&info).unwrap();
            let target = dir.path().join("other.info");
            fs::write(&target, "supported_extensions = gb").unwrap();
            std::os::unix::fs::symlink(target, info).unwrap();
            assert_eq!(supports(&library, "gb"), None);
        }
    }
}
