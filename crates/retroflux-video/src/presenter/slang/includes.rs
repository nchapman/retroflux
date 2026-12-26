//! Bound librashader-preprocess 0.12.1's recursive expansion before pack loading.
//! Keep directive parsing in sync with its src/include.rs (not a C preprocessor).
use super::Result;
use librashader_presets::ShaderPreset;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 32;
const MAX_BYTES: u64 = 16 << 20;

pub(super) fn validate(preset: &ShaderPreset) -> Result<()> {
    let mut remaining = MAX_BYTES;
    let mut stack = Vec::new();
    for pass in &preset.passes {
        visit(&pass.path, false, &mut stack, &mut remaining)?;
    }
    Ok(())
}

fn visit(path: &Path, optional: bool, stack: &mut Vec<PathBuf>, remaining: &mut u64) -> Result<()> {
    let mut source = Vec::new();
    let read = File::open(path).and_then(|f| f.take(*remaining + 1).read_to_end(&mut source));
    match read {
        Ok(_) => (),
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("reading Slang source {}: {e}", path.display()).into()),
    }
    // Count each expansion, even for shared files or repeated passes.
    *remaining = remaining
        .checked_sub(source.len() as u64)
        .ok_or("Slang sources exceed 16 MiB")?;
    if stack.len() > MAX_DEPTH {
        return Err(format!(
            "Slang include depth exceeds {MAX_DEPTH}: {}",
            path.display()
        )
        .into());
    }
    // Only use canonical paths for identity. Relative includes resolve against
    // the containing file's spelling, even when that file is a symlink.
    let identity = path.canonicalize()?;
    if stack.contains(&identity) {
        return Err(format!("Slang include cycle at {}", path.display()).into());
    }
    let root = stack.is_empty();
    stack.push(identity);
    let parent = path.parent().ok_or("missing Slang source directory")?;
    // Match librashader's UTF-8 first, Windows-1252 fallback, including
    // filenames in directives (lossy decoding could follow the wrong file).
    let source = match std::str::from_utf8(&source) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => encoding_rs::WINDOWS_1252.decode_with_bom_removal(&source).0,
    };
    let mut lines = source.trim().lines();
    if root {
        lines.next(); // #version, checked by librashader
    }
    for line in lines {
        let (name, optional) = if let Some(rest) = line.strip_prefix("#include ") {
            (rest.split_once("//").map_or(rest, |(name, _)| name), false)
        } else if let Some(rest) = line.strip_prefix("#pragma include_optional") {
            (rest, true)
        } else {
            continue;
        };
        let name = name.trim().trim_matches('"');
        if name.is_empty() {
            return Err(format!("empty Slang include in {}", path.display()).into());
        }
        visit(&parent.join(name), optional, stack, remaining)?;
    }
    stack.pop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use librashader_presets::ShaderFeatures;
    use std::fs::{create_dir, write};

    fn preset(root: &Path, source: &str) -> Result<ShaderPreset> {
        let path = root.join("test.slangp");
        write(&path, "shaders = 1\nshader0 = main.slang\n")?;
        write(root.join("main.slang"), format!("#version 450\n{source}"))?;
        Ok(ShaderPreset::try_parse(path, ShaderFeatures::empty())?)
    }

    #[test]
    fn rejects_relative_cycle_through_present_optional_include() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        create_dir(root.join("sub"))?;
        let preset = preset(root, "#include \"sub/file.inc\" // comment")?;
        write(
            root.join("sub/file.inc"),
            "  #pragma include_optional\"../main.slang\"",
        )?;
        let error = validate(&preset).unwrap_err().to_string();
        assert!(error.contains("cycle"), "{error}");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_resolve_children_locally_but_cannot_hide_cycles() -> Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        create_dir(root.join("sub"))?;
        let preset = preset(root, "#include sub/link.inc")?;
        write(root.join("file.inc"), "#include child.inc")?;
        symlink("../file.inc", root.join("sub/link.inc"))?;
        write(root.join("sub/child.inc"), "// leaf")?;
        validate(&preset)?;
        write(root.join("sub/child.inc"), "#include ../file.inc")?;
        let error = validate(&preset).unwrap_err().to_string();
        assert!(error.contains("cycle"), "{error}");
        Ok(())
    }

    #[test]
    fn missing_optional_is_allowed_but_its_dependencies_are_required() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let preset = preset(
            root,
            "#pragma include_optional \"settings.inc\"\n #include ignored.inc",
        )?;
        validate(&preset)?;
        write(root.join("settings.inc"), "#include missing.inc")?;
        let error = validate(&preset).unwrap_err().to_string();
        assert!(error.contains("missing.inc"), "{error}");
        Ok(())
    }

    #[test]
    fn follows_windows_1252_include_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let preset = preset(root, "#include leaf")?;
        write(root.join("leaf"), b"#include \x80.inc")?;
        write(root.join("€.inc"), "// leaf")?;
        validate(&preset)?;
        write(root.join("€.inc"), "#include leaf")?;
        assert!(validate(&preset).unwrap_err().to_string().contains("cycle"));
        Ok(())
    }

    #[test]
    fn limits_include_depth_even_without_a_cycle() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let preset = preset(root, "#include 1")?;
        for i in 1..MAX_DEPTH {
            write(root.join(i.to_string()), format!("#include {}", i + 1))?;
        }
        let end = root.join(MAX_DEPTH.to_string());
        write(&end, "// leaf")?;
        validate(&preset)?;
        write(end, "#include extra")?;
        write(root.join("extra"), "// leaf")?;
        let error = validate(&preset).unwrap_err().to_string();
        assert!(error.contains("depth"), "{error}");
        Ok(())
    }

    #[test]
    fn charges_shared_includes_for_each_expansion_across_passes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut preset = preset(root, "#include leaf\n#include leaf")?;
        let leaf = File::create(root.join("leaf"))?;
        leaf.set_len(MAX_BYTES / 4)?;
        validate(&preset)?;
        preset.passes.push(preset.passes[0].clone());
        preset.pass_count = 2;
        let error = validate(&preset).unwrap_err().to_string();
        assert!(error.contains("16 MiB"), "{error}");
        Ok(())
    }
}
